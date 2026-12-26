// SPDX-License-Identifier: GPL-3.0-or-later
//! Files for a storage device: the `sd` and `usb` keys. Each is a parmentier
//! target: its `packages`, and the keys of wiiform's Generators, `apps` on
//! both, `bootmii` on the SD card and `rvloader` on the USB drive.
mod app;
mod bootmii;
mod rvloader;

use parmentier_core::recipe::Target;

pub use self::{app::Apps, bootmii::Bootmii, rvloader::Rvloader};

/// The SD card. BootMii reads its settings from the card, so `bootmii` goes here.
pub type SdTarget = Target<(Apps, Bootmii)>;

/// A USB drive. RVLoader reads its settings from the drive, so `rvloader` goes here.
pub type UsbTarget = Target<(Apps, Rvloader)>;

/// A Generator's error, as parmentier reports it.
fn failed(error: impl std::fmt::Display) -> parmentier_core::Error {
    parmentier_core::ErrorKind::Recipe(error.to_string()).into()
}

/// A package name of wiiform's own.
fn name(text: &str) -> parmentier_core::Result<parmentier_core::recipe::Name> {
    parmentier_core::recipe::Name::try_from(text.to_owned()).map_err(failed)
}
