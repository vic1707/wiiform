// SPDX-License-Identifier: GPL-3.0-or-later
//! The game IDs saves are keyed by.
use std::fmt;

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::title_id::TitleId;

fn id_bytes<const N: usize>(text: &str, what: &str, example: &str) -> Result<[u8; N]> {
    ensure!(
        text.len() == N
            && text
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        "{text} is not a {what}: use its {N} upper-case letters and digits, such as {example}"
    );
    Ok(text.as_bytes().try_into()?)
}

/// A Wii disc's ID: the game's four characters, then its maker's two, such as
/// RMCP01.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String", extend("pattern" = "^[A-Z0-9]{6}$"))]
pub struct WiiDiscId([u8; 6]);

impl TryFrom<String> for WiiDiscId {
    type Error = anyhow::Error;

    fn try_from(text: String) -> Result<Self> {
        Ok(Self(id_bytes(&text, "Wii disc ID", "RMCP01")?))
    }
}

impl WiiDiscId {
    /// The disc's title: its type, then the game's four characters.
    pub fn title_id(&self, kind: TitleType) -> TitleId {
        let game = u32::from_be_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]);
        TitleId::known(u64::from(kind.high()) << 32 | u64::from(game))
    }

    /// The group IOS gives the title's files: the maker code, as the disc's TMD
    /// names it.
    pub fn group_id(&self) -> u16 {
        u16::from_be_bytes([self.0[4], self.0[5]])
    }
}

impl fmt::Display for WiiDiscId {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(std::str::from_utf8(&self.0).unwrap_or_default())
    }
}

/// The type of title a disc game is, which its disc's TMD sets: the upper half
/// of its title ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TitleType {
    /// 00010000: most disc games.
    #[default]
    Disc,
    /// 00010004: a game with a channel of its own on the NAND, such as Mario
    /// Kart Wii.
    GameChannel,
}

impl TitleType {
    pub const fn high(self) -> u32 {
        match self {
            Self::Disc => 0x0001_0000,
            Self::GameChannel => 0x0001_0004,
        }
    }

    pub fn of_high(high: u32) -> Option<Self> {
        [Self::Disc, Self::GameChannel]
            .into_iter()
            .find(|kind| kind.high() == high)
    }
}

/// A GameCube game's ID: its four characters, such as GALE. Nintendont names
/// the game's memory card after it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String", extend("pattern" = "^[A-Z0-9]{4}$"))]
pub struct GcGameId([u8; 4]);

impl TryFrom<String> for GcGameId {
    type Error = anyhow::Error;

    fn try_from(text: String) -> Result<Self> {
        Ok(Self(id_bytes(&text, "GameCube game ID", "GALE")?))
    }
}

impl GcGameId {
    /// Whether the game is a Japanese or Korean release, whose cards use
    /// Shift-JIS: the region letter ends the ID.
    pub fn is_japanese(&self) -> bool {
        matches!(self.0[3], b'J' | b'K')
    }
}

impl fmt::Display for GcGameId {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(std::str::from_utf8(&self.0).unwrap_or_default())
    }
}
