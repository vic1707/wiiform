// SPDX-License-Identifier: GPL-3.0-or-later
//! Game saves a recipe puts in place: Wii saves for the NAND or RVLoader's
//! emulated NAND, and GameCube saves as Nintendont memory cards.
pub mod gamecube;
pub mod id;
pub mod wii;

/// Who may read and write a NAND entry: the owner, the group or others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    None,
    Read,
    Write,
    ReadWrite,
}

impl Access {
    /// The access two permission bits give.
    pub(crate) fn from_bits(bits: u8) -> Self {
        match bits & 3 {
            0 => Self::None,
            1 => Self::Read,
            2 => Self::Write,
            _ => Self::ReadWrite,
        }
    }
}
