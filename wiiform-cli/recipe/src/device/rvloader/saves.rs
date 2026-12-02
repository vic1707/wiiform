// SPDX-License-Identifier: GPL-3.0-or-later
//! Saves RVLoader's games find on the drive.
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;

use super::super::CardPath;
use crate::save::{
    gamecube::GcCards,
    wii::{WiiSave, WiiSaves},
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
    wii: Option<WiiSaves>,
    /// GameCube saves: each game's .gci files, keyed by its four-character ID,
    /// gathered into the 59-block memory card Nintendont reads,
    /// /saves/<ID>.raw.
    #[serde(default)]
    gc: Option<GcCards>,
}

/// The title's folder in the emulated NAND, `title/<type>/<game>`.
fn title_folder(save: &WiiSave) -> String {
    let title = save.title_id().to_string();
    format!("{EMUNAND}/title/{}/{}", &title[..8], &title[8..])
}

impl RvloaderSaves {
    fn wii_saves(&self) -> impl Iterator<Item = &WiiSave> {
        self.wii
            .iter()
            .flat_map(WiiSaves::iter)
            .map(|(_, save)| save)
    }

    pub(super) fn files(&self) -> Result<Vec<(CardPath, Vec<u8>)>> {
        ensure!(
            self.wii.is_some() || self.gc.is_some(),
            "rvloader saves lists neither wii nor gc saves"
        );
        let mut files = Vec::new();
        for save in self.wii_saves() {
            let folder = title_folder(save);
            for entry in save.entries() {
                if let Some(data) = &entry.data {
                    let path = CardPath::try_from(format!("{folder}/data/{}", entry.path))?;
                    files.push((path, data.clone()));
                }
            }
        }
        for (game, card) in self.gc.iter().flat_map(GcCards::iter) {
            let path = CardPath::try_from(format!("/saves/{game}.raw"))?;
            files.push((path, card.bytes().to_vec()));
        }
        Ok(files)
    }

    /// The folders of each Wii title, as RVLoader's ES makes them when it
    /// creates a title (`content`, `data` and the ticket folder), and the
    /// save's own folders.
    ///
    /// RVLoader's ES makes them only when `data` is missing; with `data`
    /// present and `content` missing, it cannot store the disc's TMD and the
    /// game cannot reach its save.
    pub(super) fn folders(&self) -> Result<Vec<CardPath>> {
        let mut folders = Vec::new();
        for save in self.wii_saves() {
            let folder = title_folder(save);
            let kind = &save.title_id().to_string()[..8];
            for path in [
                format!("{folder}/content"),
                format!("{folder}/data"),
                format!("{EMUNAND}/ticket/{kind}"),
            ] {
                folders.push(CardPath::try_from(path)?);
            }
            for entry in save.entries().iter().filter(|entry| entry.data.is_none()) {
                folders.push(CardPath::try_from(format!("{folder}/data/{}", entry.path))?);
            }
        }
        Ok(folders)
    }
}
