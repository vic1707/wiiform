// SPDX-License-Identifier: GPL-3.0-or-later
//! The recipe Wiiform works from, as serde reads it.
//!
//! Each top-level key has a module of the same name. Deserializing a
//! [`Recipe`] reads, downloads and checks every file it names.
use std::{io::Read, path::Path};

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_saphyr::Spanned;

mod archive;
mod defaults;
pub mod device;
mod files;
mod github;
pub mod nand;
mod region;
pub mod save;
mod schema;
mod source;
#[cfg(test)]
mod tests;
mod title_id;
mod wad;
pub mod yaml;

pub use self::{
    defaults::Defaulted,
    device::{SdTarget, UsbTarget},
    files::{ResolvedPath, open_regular_file, read_bounded},
    nand::{
        Nand,
        hbc::Hbc,
        menu::Menu,
        priiloader::Priiloader,
        remove::RemovableChannel,
        rvloader::Rvloader,
        setup::Setup,
        titles::{Channel, Cios, Ios},
    },
    region::Region,
    title_id::TitleId,
    wad::{Sha256, Wad},
};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// The NAND image to build.
    pub nand: Nand,
    /// Files for the SD card, published in sd/ next to nand.bin and keys.bin:
    /// a parmentier target, with `apps` and `bootmii`.
    #[schemars(with = "Option<SdTarget>")]
    pub sd: Option<Spanned<SdTarget>>,
    /// Files for a USB drive, published in usb/: a parmentier target, with
    /// `apps` and `rvloader`.
    #[schemars(with = "Option<UsbTarget>")]
    pub usb: Option<Spanned<UsbTarget>>,
    /// The keys the recipe left out that Wiiform filled in, sorted by key.
    #[serde(skip)]
    #[schemars(skip)]
    pub defaulted: Vec<Defaulted>,
}

impl Recipe {
    /// Reads a recipe whose local paths are relative to `directory`.
    /// Reads the recipe, its relative paths starting at `directory`. The
    /// NAND's files are read now; the `sd` and `usb` files are only planned:
    /// [`Recipe::devices`] gives them to parmentier.
    pub fn read(input: impl Read, directory: &Path) -> Result<Self> {
        let (recipe, defaulted) = crate::defaults::collect(|| {
            crate::source::relative_to(directory.to_owned(), || {
                serde_saphyr::from_reader_with_options(input, crate::yaml::options())
            })
        });
        let mut recipe: Self = recipe.context("invalid recipe")?;
        recipe.validate()?;
        // rvloader sets Priiloader's autoboot and return_to, which it requires left out.
        recipe.defaulted = (defaulted.into_iter())
            .filter(|defaulted| {
                recipe.nand.rvloader.is_none()
                    || !["nand.priiloader.autoboot", "nand.priiloader.return_to"]
                        .contains(&defaulted.key)
            })
            .collect();
        recipe.defaulted.sort_by_key(|defaulted| defaulted.key);
        Ok(recipe)
    }

    /// The `sd` and `usb` targets as a parmentier recipe, or none when the
    /// recipe has neither.
    pub fn devices(&self) -> Result<Option<parmentier_core::Recipe>> {
        let mut targets = Vec::new();
        if let Some(sd) = &self.sd {
            targets.push(device("sd", sd, sd.value.clone().erased())?);
        }
        if let Some(usb) = &self.usb {
            targets.push(device("usb", usb, usb.value.clone().erased())?);
        }
        if targets.is_empty() {
            return Ok(None);
        }
        Ok(Some(parmentier_core::Recipe::from_targets(
            targets,
            parmentier_core::recipe::Limits::default(),
        )?))
    }

    /// Checks what the types cannot express. Call it again after changing a field.
    pub fn validate(&self) -> Result<()> {
        self.nand.validate()?;
        self.devices()?;
        Ok(())
    }
}

/// The device `key`, at the place `spanned` holds in the recipe.
fn device<T>(
    key: &str,
    spanned: &Spanned<T>,
    target: parmentier_core::recipe::Target,
) -> Result<
    parmentier_core::recipe::Entry<parmentier_core::recipe::Name, parmentier_core::recipe::Target>,
> {
    Ok(parmentier_core::recipe::Entry {
        key: parmentier_core::recipe::Name::try_from(key.to_owned())
            .map_err(|error| anyhow::anyhow!("{error}"))?,
        pos: parmentier_core::recipe::Pos {
            line: spanned.referenced.line(),
            column: spanned.referenced.column(),
        },
        value: target,
    })
}

/// The JSON Schema of a recipe, for editors.
///
/// Menu-dependent rules and file checks are beyond what a schema can express;
/// reading a [`Recipe`] enforces those.
pub fn json_schema() -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&schemars::schema_for!(Recipe))
}
