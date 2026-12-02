// SPDX-License-Identifier: GPL-3.0-or-later
//! The `file` key: the executable Priiloader keeps as its boot file.
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::source::Pinned;

/// The largest boot file Priiloader's NAND copy takes.
const LIMIT: usize = 32 * 1024 * 1024;
const HEADER: usize = 0x100;
const SECTIONS: usize = 18;

/// The executable Priiloader keeps on the NAND as its boot file and starts
/// where `autoboot` or `return_to` is `file`. Priiloader's menu starts it too,
/// as its installed file.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriiloaderFile {
    /// The DOL, such as an app's boot.dol or a forwarder, from any source with
    /// `sha256` as for WADs.
    dol: Pinned,
    /// Start it with hardware access (AHBPROT off), as an app whose meta.xml
    /// has `<ahb_access/>` needs.
    hardware_access: bool,
}

// The DOL's bytes and the option. No doc comment: the schema describes `PriiloaderFile`.
#[derive(Clone, derive_more::Debug, Eq, PartialEq, Deserialize, JsonSchema)]
#[serde(try_from = "PriiloaderFile")]
#[schemars(with = "PriiloaderFile")]
pub struct BootFile {
    #[debug("{} bytes", dol.len())]
    pub dol: Vec<u8>,
    pub hardware_access: bool,
}

impl TryFrom<PriiloaderFile> for BootFile {
    type Error = anyhow::Error;

    fn try_from(file: PriiloaderFile) -> Result<Self> {
        let dol = file.dol.read()?;
        check_dol(&dol)?;
        Ok(Self {
            dol,
            hardware_access: file.hardware_access,
        })
    }
}

/// What Priiloader can load: a DOL header whose sections lie in the file, at
/// least one section, and an entry point.
fn check_dol(dol: &[u8]) -> Result<()> {
    ensure!(
        dol.len() > HEADER && dol.len() <= LIMIT,
        "a boot file must be a DOL of at most 32 MiB"
    );
    let word = |at: usize| u64::from(u32::from_be_bytes(dol[at..at + 4].try_into().unwrap()));
    let mut loads_something = false;
    for section in 0..SECTIONS {
        let (offset, size) = (word(section * 4), word(0x90 + section * 4));
        if size == 0 {
            continue;
        }
        ensure!(
            offset >= HEADER as u64 && offset + size <= dol.len() as u64,
            "the boot file is not a DOL: section {section} lies outside it"
        );
        loads_something = true;
    }
    ensure!(
        loads_something && word(0xE0) != 0,
        "the boot file is not a DOL: it loads nothing or has no entry point"
    );
    Ok(())
}
