// SPDX-License-Identifier: GPL-3.0-or-later
//! The files the Wii Menu creates the first time a console starts and that games
//! rely on: WiiConnect24's, under `/shared2/wc24`. Without them Mario Kart Wii
//! cannot create a save, so every build writes them.
//!
//! They come from a console after its first start, cleaned by
//! `tools/wc24-first-boot.py`: the configuration holds no Wii number yet (the
//! Wii Menu generates it) and the download list holds no tasks.
use std::io::{Cursor, Read};

use anyhow::{Context, Result, ensure};

use crate::native::{Access, NewEntry};

const ARCHIVE: &[u8] = include_bytes!("../assets/wc24/first-boot.zip");
const ROOT: &str = "/shared2/wc24";

/// Who owns an entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owner {
    /// The Wii Menu (uid 0x1000, gid 1).
    SystemMenu,
    /// The WiiConnect24 service (uid and gid 12).
    Kd,
}

impl Owner {
    const fn ids(self) -> (u32, u16) {
        match self {
            Self::SystemMenu => (0x1000, 1),
            Self::Kd => (12, 12),
        }
    }
}

/// An entry under `ROOT` (`""` is `ROOT` itself), with a file's size.
struct Entry {
    name: &'static str,
    owner: Owner,
    size: Option<usize>,
}

const fn directory(name: &'static str) -> Entry {
    Entry {
        name,
        owner: Owner::SystemMenu,
        size: None,
    }
}

const fn file(name: &'static str, owner: Owner, size: usize) -> Entry {
    Entry {
        name,
        owner,
        size: Some(size),
    }
}

/// Every entry, a parent before its children, as the Wii Menu creates them. All
/// of them can be read and written by anyone.
const ENTRIES: [Entry; 12] = [
    directory(""),
    directory("mbox"),
    file("nwc24msg.cfg", Owner::SystemMenu, 0x400),
    file("nwc24msg.cbk", Owner::SystemMenu, 0x400),
    file("nwc24fl.bin", Owner::SystemMenu, 0x8060),
    file("nwc24fls.bin", Owner::SystemMenu, 0x3200),
    file("nwc24dl.bin", Owner::SystemMenu, 0xf800),
    file("misc.bin", Owner::Kd, 0x400),
    file("mbox/wc24send.ctl", Owner::SystemMenu, 0x4000),
    file("mbox/wc24recv.ctl", Owner::SystemMenu, 0x8000),
    file("mbox/wc24send.mbx", Owner::SystemMenu, 0x20_0000),
    file("mbox/wc24recv.mbx", Owner::SystemMenu, 0x70_0000),
];

/// The first-boot entries with their contents.
pub struct FirstBoot(Vec<(String, Owner, Option<Vec<u8>>)>);

impl FirstBoot {
    /// Reads the embedded files and checks them against the entry list.
    pub fn load() -> Result<Self> {
        let mut zip =
            zip::ZipArchive::new(Cursor::new(ARCHIVE)).context("invalid first-boot archive")?;
        let files = ENTRIES.iter().filter(|entry| entry.size.is_some()).count();
        ensure!(
            zip.len() == files,
            "the first-boot archive holds {} files, not {files}",
            zip.len()
        );
        let mut loaded = Vec::with_capacity(ENTRIES.len());
        for entry in &ENTRIES {
            let path = match entry.name {
                "" => ROOT.to_owned(),
                name => format!("{ROOT}/{name}"),
            };
            let data = match entry.size {
                None => None,
                Some(size) => {
                    let mut member = (zip.by_name(entry.name))
                        .with_context(|| format!("the first-boot archive lacks {}", entry.name))?;
                    let mut bytes = Vec::with_capacity(size);
                    member.read_to_end(&mut bytes)?;
                    ensure!(
                        bytes.len() == size,
                        "first-boot file {} is not {size} bytes",
                        entry.name
                    );
                    Some(bytes)
                }
            };
            loaded.push((path, entry.owner, data));
        }
        Ok(Self(loaded))
    }

    /// The entries to create, parents first.
    pub fn entries(&self) -> Vec<NewEntry<'_>> {
        (self.0.iter())
            .map(|(path, owner, data)| {
                let (uid, gid) = owner.ids();
                NewEntry {
                    path,
                    uid,
                    gid,
                    access: [Access::ReadWrite; 3],
                    data: data.as_deref(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn data<'a>(entries: &'a [NewEntry<'_>], path: &str) -> &'a [u8] {
        (entries.iter())
            .find(|entry| entry.path == path)
            .and_then(|entry| entry.data)
            .unwrap_or_else(|| panic!("no file {path}"))
    }

    #[test]
    fn the_wc24_tree_comes_parents_first_with_its_owners() -> Result<()> {
        let first_boot = FirstBoot::load()?;
        let entries = first_boot.entries();
        assert_eq!(entries.len(), 12);
        for (index, entry) in entries.iter().enumerate() {
            let parent = entry.path.rsplit_once('/').map_or("", |(parent, _)| parent);
            assert!(
                parent == "/shared2"
                    || entries[..index]
                        .iter()
                        .any(|earlier| earlier.path == parent),
                "{} comes before its parent",
                entry.path
            );
            assert_eq!(entry.access, [Access::ReadWrite; 3]);
        }
        let owners: Vec<_> = (entries.iter())
            .filter(|entry| (entry.uid, entry.gid) != (0x1000, 1))
            .map(|entry| (entry.path, entry.uid, entry.gid))
            .collect();
        assert_eq!(owners, [("/shared2/wc24/misc.bin", 12, 12)]);
        Ok(())
    }

    #[test]
    fn the_configuration_has_no_wii_number_yet() -> Result<()> {
        let first_boot = FirstBoot::load()?;
        let entries = first_boot.entries();
        let config = data(&entries, "/shared2/wc24/nwc24msg.cfg");
        assert_eq!(&config[..4], b"WcCf");
        // The Wii number, its generation count, the creation stage, the password
        // and the mail check ID are all unset.
        assert!(
            config[0x08..0x18]
                .iter()
                .chain(&config[0x58..0x9c])
                .all(|&byte| byte == 0)
        );
        let sum = (0..0x3fc)
            .step_by(4)
            .fold(0u32, |sum, at| sum.wrapping_add(word(config, at)));
        assert_eq!(word(config, 0x3fc), sum, "checksum");
        assert_eq!(data(&entries, "/shared2/wc24/nwc24msg.cbk"), config);

        let downloads = data(&entries, "/shared2/wc24/nwc24dl.bin");
        assert_eq!(&downloads[..4], b"WcDl");
        assert!(downloads[0x80..0x800].iter().all(|&byte| byte == 0));
        for slot in 0..120_usize {
            let entry = &downloads[0x800 + slot * 0x200..0xa00 + slot * 0x200];
            assert_eq!(entry[..3], [0, slot as u8, 0xff], "slot {slot}");
            assert!(entry[3..].iter().all(|&byte| byte == 0), "slot {slot}");
        }
        for mailbox in ["send", "recv"] {
            let control = data(&entries, &format!("/shared2/wc24/mbox/wc24{mailbox}.ctl"));
            assert_eq!(word(control, 8), 0, "{mailbox} lists no mail");
        }
        Ok(())
    }
}
