// SPDX-License-Identifier: GPL-3.0-or-later
//! Saves on the USB drive. parmentier fetches and checks each save's file;
//! [`SaveFiles`] then decodes them into RVLoader's emulated NAND and
//! Nintendont's memory cards.
use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use parmentier_core::recipe::{
    keyed::One,
    package::Source,
    path::{DirPath, FilePath},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use crate::save::{
    gamecube::card_of,
    id::{GcGameId, TitleType, WiiDiscId},
    wii::{SaveKind, WiiSave, save_of},
};

/// RVLoader's emulated NAND on the drive.
const EMUNAND: &str = "/rvloader/Hiidra/emunand";

/// Saves on the drive: Wii saves in RVLoader's emulated NAND, GameCube saves
/// as Nintendont memory cards.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RvloaderSaves {
    /// Wii disc game saves, keyed by the six-character disc ID, written to
    /// /rvloader/Hiidra/emunand/title/<type>/<game>/data/. RVLoader reads
    /// them when the game's `usb_saves` is on. The title also gets the empty
    /// content/ folder and /rvloader/Hiidra/emunand/ticket/<type>/, as
    /// RVLoader makes them for a title it creates.
    #[serde(default)]
    #[schemars(extend("minProperties" = 1))]
    wii: Option<BTreeMap<WiiDiscId, SaveFile>>,
    /// GameCube saves: each game's .gci files, keyed by its four-character ID,
    /// gathered into the 59-block memory card Nintendont reads,
    /// /saves/<ID>.raw.
    #[serde(default)]
    #[schemars(extend("minProperties" = 1))]
    gc: Option<BTreeMap<GcGameId, Vec<One<Source>>>>,
}

/// A Wii save, as a recipe gives it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SaveFile {
    /// data.bin, the file the Wii Menu's Data Management copies to an SD card
    /// (private/wii/title/<4 characters>/data.bin). Its files keep the access
    /// it records.
    DataBin(One<Source>),
    /// The save's files: an archive, and the game's title type.
    Files(LooseFiles),
}

/// A save as loose files.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LooseFiles {
    /// An archive (zip or RAR) of the save's files: the folder holding
    /// banner.bin becomes the save's data folder. Files and folders get
    /// read-write access for the owner, group and others.
    archive: One<Source>,
    /// The game's title type, which a data.bin records but loose files do not:
    /// `disc` (00010000, most games) or `game_channel` (00010004, games with a
    /// NAND channel such as Mario Kart Wii). Defaults to `disc`.
    #[serde(default)]
    title_type: TitleType,
}

/// What each input of [`SaveFiles`] holds, in the order the inputs come.
#[derive(Clone, Debug)]
pub(super) enum Input {
    /// A Wii save.
    Wii(WiiDiscId, SaveKind),
    /// The `count` .gci files of a GameCube game, one input each.
    Gc(GcGameId, usize),
}

impl RvloaderSaves {
    /// The sources to fetch, and what each holds.
    pub(super) fn inputs(&self) -> Result<(Vec<Source>, Vec<Input>)> {
        ensure!(
            self.wii.is_some() || self.gc.is_some(),
            "rvloader saves lists neither wii nor gc saves"
        );
        let mut sources = Vec::new();
        let mut inputs = Vec::new();
        for (id, file) in self.wii.iter().flatten() {
            let (source, kind) = match file {
                SaveFile::DataBin(source) => (source, SaveKind::DataBin),
                SaveFile::Files(loose) => (&loose.archive, SaveKind::Files(loose.title_type)),
            };
            sources.push(source.0.clone());
            inputs.push(Input::Wii(id.clone(), kind));
        }
        for (game, files) in self.gc.iter().flatten() {
            ensure!(
                !files.is_empty(),
                "card {game}: list at least one .gci file"
            );
            sources.extend(files.iter().map(|file| file.0.clone()));
            inputs.push(Input::Gc(game.clone(), files.len()));
        }
        Ok((sources, inputs))
    }
}

/// The title's folder in the emulated NAND, `title/<type>/<game>`.
fn title_folder(save: &WiiSave) -> String {
    let title = save.title_id().to_string();
    format!("{EMUNAND}/title/{}/{}", &title[..8], &title[8..])
}

/// Files to write, each with its bytes.
type Files = Vec<(FilePath, Vec<u8>)>;

/// The files and folders of the saves, from the bytes of their inputs.
pub(super) fn files(inputs: &[Input], bytes: &[Vec<u8>]) -> Result<(Files, Vec<DirPath>)> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut bytes = bytes.iter();
    for input in inputs {
        match input {
            Input::Wii(id, kind) => {
                let data = bytes.next().context("a save's file is missing")?;
                let save = save_of(id, *kind, data).with_context(|| format!("save {id}"))?;
                wii_files(&save, &mut files, &mut folders)?;
            }
            Input::Gc(game, count) => {
                let gci: Vec<&[u8]> = bytes.by_ref().take(*count).map(Vec::as_slice).collect();
                ensure!(gci.len() == *count, "card {game}: a .gci file is missing");
                let card = card_of(game, &gci).with_context(|| format!("card {game}"))?;
                files.push((path(format!("/saves/{game}.raw"))?, card.bytes().to_vec()));
            }
        }
    }
    Ok((files, folders))
}

/// A Wii save's files in the emulated NAND, and the folders of its title, as
/// RVLoader's ES makes them when it creates a title (`content`, `data` and
/// the ticket folder), and the save's own folders.
///
/// RVLoader's ES makes them only when `data` is missing; with `data` present
/// and `content` missing, it cannot store the disc's TMD and the game cannot
/// reach its save.
fn wii_files(save: &WiiSave, files: &mut Files, folders: &mut Vec<DirPath>) -> Result<()> {
    let folder = title_folder(save);
    let kind = &save.title_id().to_string()[..8];
    for made in [
        format!("{folder}/content"),
        format!("{folder}/data"),
        format!("{EMUNAND}/ticket/{kind}"),
    ] {
        folders.push(dir(made)?);
    }
    for entry in save.entries() {
        match &entry.data {
            Some(data) => {
                files.push((path(format!("{folder}/data/{}", entry.path))?, data.clone()))
            }
            None => folders.push(dir(format!("{folder}/data/{}", entry.path))?),
        }
    }
    Ok(())
}

fn path(text: String) -> Result<FilePath> {
    FilePath::try_from(text).map_err(|error| anyhow::anyhow!("{error}"))
}

fn dir(text: String) -> Result<DirPath> {
    DirPath::try_from(text).map_err(|error| anyhow::anyhow!("{error}"))
}

/// The inputs, for the build identity.
pub(super) fn describe(inputs: &[Input]) -> serde_json::Value {
    inputs
        .iter()
        .map(|input| match input {
            Input::Wii(id, SaveKind::DataBin) => json!({"wii": id.to_string(), "data_bin": true}),
            Input::Wii(id, SaveKind::Files(kind)) => {
                json!({"wii": id.to_string(), "files": kind.high()})
            }
            Input::Gc(game, count) => json!({"gc": game.to_string(), "files": count}),
        })
        .collect()
}
