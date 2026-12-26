// SPDX-License-Identifier: GPL-3.0-or-later
//! Wii saves: the files of a game's data folder, decoded from the Wii Menu's SD
//! export (`data.bin`) or taken from an archive of the folder.
//!
//! The `data.bin` layout follows WiiQt's `savedatabin.cpp` and Dolphin's
//! `WiiSave.cpp`: a header encrypted with the SD key holding the banner, a
//! plain backup header, then one header per entry with each file's data
//! encrypted on its own.
use std::{collections::BTreeMap, fmt};

use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::NoPadding};
use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{
    Access,
    id::{TitleType, WiiDiscId},
};
use crate::title_id::TitleId;
use crate::{archive, source::Pinned};

/// The key, IV and MD5 blanker every Wii uses for data.bin.
pub(crate) const SD_KEY: [u8; 16] = [
    0xab, 0x01, 0xb9, 0xd8, 0xe1, 0x62, 0x2b, 0x08, 0xaf, 0xba, 0xd8, 0x4d, 0xbf, 0xc2, 0xa5, 0x5d,
];
pub(crate) const SD_IV: [u8; 16] = [
    0x21, 0x67, 0x12, 0xe6, 0xaa, 0x1f, 0x68, 0x9f, 0x95, 0xc5, 0xa2, 0x23, 0x24, 0xdc, 0x6a, 0x98,
];
pub(crate) const MD5_BLANKER: [u8; 16] = [
    0x0e, 0x65, 0x37, 0x81, 0x99, 0xbe, 0x45, 0x17, 0xab, 0x06, 0xec, 0x22, 0x45, 0x1a, 0x57, 0x93,
];
const HEADER_SIZE: usize = 0xF0C0;
const BANNER_OFFSET: usize = 0x20;
/// A banner is the base banner and one to eight icons.
const BANNER_BASE: usize = 0x60A0;
const BANNER_ICON: usize = 0x1200;
const BANNER_MAX: usize = 0xF0A0;
const BACKUP_HEADER_SIZE: usize = 0x80;
const BACKUP_LISTED_SIZE: u32 = 0x70;
const BACKUP_MAGIC: u32 = 0x426B_0001;
/// The certificates after the files, counted in the backup header's total.
const CERTIFICATES_SIZE: u32 = 0x3C0;
const FILE_HEADER_SIZE: usize = 0x80;
const FILE_MAGIC: u32 = 0x03AD_F17E;
/// File data is padded to this many bytes.
const FILE_ALIGN: usize = 0x40;
/// The longest name the NAND's file system stores.
const NAME_LIMIT: usize = 12;

/// The owner's, group's and others' access from a save's permission byte,
/// two bits each.
fn access_of(permissions: u8) -> [Access; 3] {
    [permissions >> 4, permissions >> 2, permissions].map(Access::from_bits)
}

/// One entry of a save's data folder.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path below the data folder, such as `banner.bin` or `dir/file`.
    pub path: String,
    /// The owner's, group's and others' access.
    pub access: [Access; 3],
    /// The file's bytes; `None` for a folder.
    pub data: Option<Vec<u8>>,
}

impl fmt::Debug for Entry {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match &self.data {
            Some(data) => write!(formatter, "{} ({} bytes)", self.path, data.len()),
            None => write!(formatter, "{}/", self.path),
        }
    }
}

/// A Wii save, as a recipe gives it.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SaveFile {
    /// data.bin, the file the Wii Menu's Data Management copies to an SD card
    /// (private/wii/title/<4 characters>/data.bin). Its files keep the access
    /// it records.
    DataBin(Pinned),
    /// The save's files: an archive, and the game's title type.
    Files(LooseFiles),
}

/// A save as loose files.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LooseFiles {
    /// An archive (zip or RAR) of the save's files: the folder holding
    /// banner.bin becomes the save's data folder. Files and folders get
    /// read-write access for the owner, group and others.
    archive: Pinned,
    /// The game's title type, which a data.bin records but loose files do not:
    /// `disc` (00010000, most games) or `game_channel` (00010004, games with a
    /// NAND channel such as Mario Kart Wii). Defaults to `disc`.
    #[serde(default)]
    title_type: TitleType,
}

/// A Wii save: the title it belongs to, and its data folder's entries,
/// parents before their contents.
#[derive(Debug)]
pub struct WiiSave {
    title: TitleId,
    entries: Vec<Entry>,
}

impl WiiSave {
    pub fn title_id(&self) -> TitleId {
        self.title
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// Wii saves, keyed by each game's six-character disc ID.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(try_from = "BTreeMap<WiiDiscId, SaveFile>")]
#[schemars(with = "BTreeMap<WiiDiscId, SaveFile>", extend("minProperties" = 1))]
pub struct WiiSaves(BTreeMap<WiiDiscId, WiiSave>);

impl WiiSaves {
    pub fn iter(&self) -> impl Iterator<Item = (&WiiDiscId, &WiiSave)> {
        self.0.iter()
    }
}

impl TryFrom<BTreeMap<WiiDiscId, SaveFile>> for WiiSaves {
    type Error = anyhow::Error;

    fn try_from(saves: BTreeMap<WiiDiscId, SaveFile>) -> Result<Self> {
        ensure!(!saves.is_empty(), "list at least one save");
        (saves.into_iter())
            .map(|(id, file)| {
                let save = match file {
                    SaveFile::DataBin(pinned) => {
                        pinned.read().map(|bytes| (SaveKind::DataBin, bytes))
                    }
                    SaveFile::Files(loose) => (loose.archive.read())
                        .map(|bytes| (SaveKind::Files(loose.title_type), bytes)),
                }
                .and_then(|(kind, bytes)| save_of(&id, kind, &bytes))
                // Serde shows only an error's message: keep its causes in it.
                .map_err(|error| anyhow::anyhow!("save {id}: {error:#}"))?;
                Ok((id, save))
            })
            .collect::<Result<_>>()
            .map(Self)
    }
}

/// How a recipe gives a Wii save.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SaveKind {
    /// A data.bin, which records the title.
    DataBin,
    /// An archive of the save's files, and the game's title type.
    Files(TitleType),
}

/// The save of the game `id`, from its data.bin or archive.
pub(crate) fn save_of(id: &WiiDiscId, kind: SaveKind, bytes: &[u8]) -> Result<WiiSave> {
    let (title, entries) = match kind {
        SaveKind::DataBin => data_bin(bytes, id)?,
        SaveKind::Files(title_type) => (id.title_id(title_type), loose_files(bytes)?),
    };
    Ok(WiiSave {
        title,
        entries: ordered(entries)?,
    })
}

fn be_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn decrypt(iv: &[u8; 16], data: &mut [u8]) -> Result<()> {
    cbc::Decryptor::<aes::Aes128>::new(&SD_KEY.into(), &(*iv).into())
        .decrypt_padded::<NoPadding>(data)
        .map_err(|_| anyhow::anyhow!("data.bin holds a block of the wrong size"))?;
    Ok(())
}

/// The title and entries of a data.bin, which must be the save of `id`'s
/// game. The title type is the one the data.bin records.
pub(crate) fn data_bin(bytes: &[u8], id: &WiiDiscId) -> Result<(TitleId, Vec<Entry>)> {
    ensure!(
        bytes.len() >= HEADER_SIZE + BACKUP_HEADER_SIZE,
        "data.bin is too short to be a Wii save"
    );
    let mut header = bytes[..HEADER_SIZE].to_vec();
    decrypt(&SD_IV, &mut header)?;
    let stored_md5: [u8; 16] = header[0x0E..0x1E].try_into()?;
    header[0x0E..0x1E].copy_from_slice(&MD5_BLANKER);
    ensure!(
        Md5::digest(&header)[..] == stored_md5,
        "data.bin fails its header check: it is not a Wii save, or it is damaged"
    );
    // Disc games are of either title type; the data.bin says which.
    let recorded = u64::from_be_bytes(header[0..8].try_into()?);
    let title = TitleType::of_high((recorded >> 32) as u32)
        .map(|kind| id.title_id(kind))
        .filter(|title| title.as_u64() == recorded)
        .with_context(|| {
            format!("data.bin is the save of title {recorded:016x}, not of the disc game {id}")
        })?;
    let banner_size = be_u32(&header, 8) as usize;
    ensure!(
        (BANNER_BASE + BANNER_ICON..=BANNER_MAX).contains(&banner_size)
            && (banner_size - BANNER_BASE).is_multiple_of(BANNER_ICON),
        "data.bin's banner has an unsupported size"
    );
    let mut entries = vec![Entry {
        path: "banner.bin".to_owned(),
        access: access_of(header[0x0C]),
        data: Some(header[BANNER_OFFSET..BANNER_OFFSET + banner_size].to_vec()),
    }];

    let backup = &bytes[HEADER_SIZE..HEADER_SIZE + BACKUP_HEADER_SIZE];
    ensure!(
        be_u32(backup, 0) == BACKUP_LISTED_SIZE && be_u32(backup, 4) == BACKUP_MAGIC,
        "data.bin has no backup header"
    );
    let count = be_u32(backup, 0x0C);
    ensure!(
        be_u32(backup, 0x10).checked_add(CERTIFICATES_SIZE) == Some(be_u32(backup, 0x1C)),
        "data.bin's backup header has inconsistent sizes"
    );
    let mut offset = HEADER_SIZE + BACKUP_HEADER_SIZE;
    for index in 0..count {
        let file = (bytes.get(offset..offset + FILE_HEADER_SIZE))
            .with_context(|| format!("data.bin ends inside entry {index}'s header"))?;
        ensure!(
            be_u32(file, 0) == FILE_MAGIC,
            "data.bin entry {index} has a damaged header"
        );
        let size = be_u32(file, 4) as usize;
        let name = &file[0x0B..0x4B];
        let name = &name[..name
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(name.len())];
        let path = String::from_utf8(name.to_vec())
            .with_context(|| format!("data.bin entry {index} has a name that is not text"))?;
        let access = access_of(file[0x08]);
        let iv: [u8; 16] = file[0x50..0x60].try_into()?;
        offset += FILE_HEADER_SIZE;
        let data = match file[0x0A] {
            1 => {
                let padded = size.next_multiple_of(FILE_ALIGN);
                let mut data = (bytes.get(offset..offset + padded))
                    .with_context(|| format!("data.bin ends inside {path}"))?
                    .to_vec();
                decrypt(&iv, &mut data)?;
                data.truncate(size);
                offset += padded;
                Some(data)
            }
            2 => None,
            kind => bail!("data.bin entry {path} has unknown type {kind}"),
        };
        entries.push(Entry { path, access, data });
    }
    Ok((title, entries))
}

/// The entries of an archive of the save's files: the folder holding
/// banner.bin is the data folder, and every file must be inside it.
pub(crate) fn loose_files(bytes: &[u8]) -> Result<Vec<Entry>> {
    let files = archive::files(bytes)?;
    let mut roots: Vec<&str> = (files.iter())
        .filter_map(|(name, _)| match name.rsplit_once('/') {
            Some((folder, "banner.bin")) => Some(&name[..folder.len() + 1]),
            None if name == "banner.bin" => Some(""),
            _ => None,
        })
        .collect();
    roots.sort_unstable();
    roots.dedup();
    let root = match roots[..] {
        [root] => root.to_owned(),
        [] => bail!("the archive holds no banner.bin"),
        _ => bail!(
            "the archive holds several saves (banner.bin in {}): give one per archive",
            roots
                .iter()
                .map(|root| format!("/{root}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let read_write = [Access::ReadWrite; 3];
    let mut entries = Vec::new();
    for (name, data) in files {
        let path = (name.strip_prefix(&root))
            .with_context(|| format!("{name} is outside the save's folder (/{root})"))?;
        // The folders above a file come first, once each.
        let mut folder = String::new();
        for part in path
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map_or(&[][..], |(_, parents)| parents)
        {
            if !folder.is_empty() {
                folder.push('/');
            }
            folder.push_str(part);
            let entry = Entry {
                path: folder.clone(),
                access: read_write,
                data: None,
            };
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
        entries.push(Entry {
            path: path.to_owned(),
            access: read_write,
            data: Some(data),
        });
    }
    Ok(entries)
}

/// Checks the entries' names and puts each folder before its contents.
fn ordered(mut entries: Vec<Entry>) -> Result<Vec<Entry>> {
    for entry in &entries {
        for name in entry.path.split('/') {
            ensure!(
                (1..=NAME_LIMIT).contains(&name.len())
                    && name != "."
                    && name != ".."
                    && name.bytes().all(|byte| byte.is_ascii_graphic()),
                "{}: NAND names are 1 to 12 printable ASCII characters",
                entry.path
            );
        }
    }
    // A path sorts before every path inside it.
    entries.sort_by(|a, b| a.path.split('/').cmp(b.path.split('/')));
    for pair in entries.windows(2) {
        ensure!(
            pair[0].path != pair[1].path,
            "the save lists {} twice",
            pair[0].path
        );
    }
    for entry in &entries {
        if let Some((parent, _)) = entry.path.rsplit_once('/') {
            ensure!(
                (entries.iter()).any(|other| other.path == parent && other.data.is_none()),
                "{}: the save has no folder {parent}",
                entry.path
            );
        }
    }
    Ok(entries)
}
