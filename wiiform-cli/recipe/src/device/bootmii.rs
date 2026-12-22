// SPDX-License-Identifier: GPL-3.0-or-later
//! BootMii's settings file, `/bootmii/bootmii.ini`. BootMii never writes it; the
//! recipe does.
//!
//! The keys come from a wiki page, not from BootMii's source, which the wiki
//! does not link: check them on a console before relying on one.
use parmentier_core::{
    generator::Generator,
    plan::{PackagePlan, PlanCx},
    recipe::{package::Source, path::FilePath, source::Newline},
};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{failed, name};

/// The `bootmii` key.
#[derive(Clone, Copy, Debug)]
pub struct Bootmii;

impl Generator for Bootmii {
    const KEY: &'static str = "bootmii";
    type Settings = BootmiiIni;

    fn plan(
        settings: &BootmiiIni,
        cx: &mut PlanCx<'_>,
    ) -> parmentier_core::Result<Vec<PackagePlan>> {
        let to = FilePath::try_from("/bootmii/bootmii.ini".to_owned()).map_err(failed)?;
        let source = Source::Inline {
            inline: settings.text()?,
            newline: Newline::Lf,
            transform: None,
        };
        Ok(vec![cx.files(&name("bootmii")?, &[(to, source)])?])
    }
}

/// The video mode BootMii sets.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum BootmiiVideo {
    Ntsc,
    Pal50,
    Pal60,
    Progressive,
}

impl BootmiiVideo {
    fn value(self) -> &'static str {
        match self {
            Self::Ntsc => "NTSC",
            Self::Pal50 => "PAL50",
            Self::Pal60 => "PAL60",
            Self::Progressive => "PROGRESSIVE",
        }
    }
}

/// What BootMii starts once its boot delay runs out.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum BootmiiAutoboot {
    /// The Homebrew Channel, through its "Launch BootMii" entry.
    Hbc,
    /// The System Menu.
    Sysmenu,
}

impl BootmiiAutoboot {
    fn value(self) -> &'static str {
        match self {
            Self::Hbc => "HBC",
            Self::Sysmenu => "SYSMENU",
        }
    }
}

/// BootMii's settings, written to `/bootmii/bootmii.ini`, one `KEY=value` line per
/// key given. A key left out keeps BootMii's own default.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BootmiiIni {
    /// The video mode BootMii sets.
    video: Option<BootmiiVideo>,
    /// What BootMii starts after the boot delay.
    autoboot: Option<BootmiiAutoboot>,
    /// BootMii's boot delay. Its unit is not documented.
    boot_delay: Option<u8>,
}

impl BootmiiIni {
    /// The file's text. Refuses settings that set no key.
    fn text(&self) -> parmentier_core::Result<String> {
        let mut lines = Vec::new();
        if let Some(video) = self.video {
            lines.push(format!("VIDEO={}", video.value()));
        }
        if let Some(autoboot) = self.autoboot {
            lines.push(format!("AUTOBOOT={}", autoboot.value()));
        }
        if let Some(delay) = self.boot_delay {
            lines.push(format!("BOOTDELAY={delay}"));
        }
        if lines.is_empty() {
            return Err(failed("bootmii sets no key"));
        }
        let mut text = lines.join("\n");
        text.push('\n');
        Ok(text)
    }
}
