// SPDX-License-Identifier: GPL-3.0-or-later
//! The `nand` key: the image Wiiform builds. Each of its keys has a module of
//! the same name.
pub mod bootmii;
pub mod hbc;
pub mod menu;
pub mod priiloader;
pub mod remove;
pub mod rvloader;
pub mod setup;
pub mod titles;
pub mod wifi;
pub mod wiimotes;

use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::save::wii::WiiSaves;

use self::{
    bootmii::Bootmii, hbc::Hbc, menu::Menu, priiloader::Priiloader, remove::RemovableChannel,
    rvloader::Rvloader, setup::Setup, titles::Titles, wifi::Wifi, wiimotes::Wiimotes,
};

/// The NAND image: stock menu, then everything installed on top of it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::schema::nand_rules)]
pub struct Nand {
    /// Stock System Menu target (4.3E, 4.3U, or 4.3J).
    pub menu: Menu,
    /// Stock channels to remove.
    #[serde(default)]
    #[schemars(transform = crate::schema::list_values::<RemovableChannel>)]
    pub remove: BTreeSet<RemovableChannel>,
    /// Supply a mapping to complete first-run setup with these settings and defaults.
    /// Omit this section or use null to run the Wii setup wizard.
    #[serde(default)]
    pub setup: Option<Setup>,
    /// Titles to install: channels, IOS and cIOS.
    #[serde(default)]
    pub titles: Titles,
    /// Optional BootMii as IOS, taken from the seed.
    #[serde(default)]
    pub bootmii: Option<Bootmii>,
    /// Optional Homebrew Channel from a tagged Reborn release or a custom WAD.
    #[serde(default)]
    pub hbc: Option<Hbc>,
    /// Optional pinned Priiloader install with its settings and hacks.
    #[serde(default)]
    pub priiloader: Option<Priiloader>,
    /// Optional RVLoader boot hook. Requires `priiloader`.
    #[serde(default)]
    pub rvloader: Option<Rvloader>,
    /// Optional Wi-Fi profile: `keep` copies the seed's, `set` writes the first profile.
    #[serde(default)]
    pub wifi: Option<Wifi>,
    /// Optional registered Wiimotes, copied from the seed. Requires `setup`.
    #[serde(default)]
    pub wiimotes: Option<Wiimotes>,
    /// Optional Wii disc game saves, keyed by the six-character disc ID, put in
    /// the NAND as if the game had made them. RVLoader reads them when the
    /// game's `usb_saves` is off.
    #[serde(default)]
    pub saves: Option<WiiSaves>,
}

impl Nand {
    /// Checks what the types cannot express. Call it again after changing a field.
    pub fn validate(&self) -> Result<()> {
        let menu = self.menu;
        if let Some(priiloader) = &self.priiloader {
            ensure!(
                priiloader.autoboot != Some(priiloader::Autoboot::BootmiiIos)
                    || self.bootmii.is_some(),
                "priiloader.autoboot: bootmii_ios requires the bootmii key"
            );
            let boots_file = priiloader.autoboot == Some(priiloader::Autoboot::File)
                || priiloader.return_to == Some(priiloader::ReturnTo::File);
            // With rvloader, the rvloader check below names the conflict.
            ensure!(
                !boots_file || priiloader.file.is_some() || self.rvloader.is_some(),
                "priiloader's autoboot or return_to: file requires priiloader.file"
            );
        }
        if let Some(setup) = &self.setup {
            ensure!(
                menu.allows_language(setup.language),
                "setup language is not supported by menu {menu}"
            );
            ensure!(
                menu.allows_country(setup.country),
                "setup country {} is not supported by menu {menu}",
                setup.country.as_alpha2()
            );
        }
        if let Some(rvloader) = &self.rvloader {
            let priiloader = (self.priiloader.as_ref())
                .context("rvloader requires a priiloader section: Priiloader starts it")?;
            ensure!(
                priiloader.autoboot.is_none() && priiloader.return_to.is_none(),
                "rvloader sets Priiloader's autoboot and return_to: remove them from priiloader"
            );
            ensure!(
                priiloader.file.is_none(),
                "rvloader installs Priiloader's file: remove file from priiloader"
            );
            if rvloader.vga {
                let display = self.setup.as_ref().map(|setup| &setup.display);
                ensure!(
                    display.is_some_and(|display| display.progressive),
                    "rvloader.vga requires setup.display.progressive: true"
                );
                ensure!(
                    menu != Menu::E43 || display.is_some_and(|display| display.pal60),
                    "rvloader.vga on menu {menu} requires setup.display.pal60: true"
                );
            }
        }
        if let Some(wifi) = &self.wifi {
            wifi.check()?;
        }
        ensure!(
            self.wiimotes.is_none() || self.setup.is_some(),
            "wiimotes requires setup: the registrations are written into SYSCONF with the settings"
        );
        // One title per IOS slot: an IOS and a cIOS, or two of either, cannot share one.
        let mut slots = HashSet::new();
        let ios = self.titles.ios.iter().map(|ios| ios.title_id());
        let cios = self.titles.cios.iter().map(|cios| cios.target.title_id());
        for title_id in ios.chain(cios) {
            ensure!(
                slots.insert(title_id),
                "titles list IOS slot {} twice",
                title_id.as_u64() as u8
            );
        }
        Ok(())
    }
}
