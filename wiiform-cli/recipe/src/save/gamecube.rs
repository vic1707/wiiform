// SPDX-License-Identifier: GPL-3.0-or-later
//! GameCube saves: `.gci` files gathered into a memory card image as
//! Nintendont reads it, `/saves/<ID>.raw` with RVLoader.
//!
//! The blank card is Nintendont's (`GenerateMemCard`, loader/source/MemCard.c)
//! at the size RVLoader asks for: RVLoader leaves `MemCardBlocks` at 0, a
//! 512 KiB card with 59 blocks for saves.
use std::{collections::BTreeMap, fmt};

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;

use super::id::GcGameId;
use crate::source::Pinned;

const BLOCK: usize = 0x2000;
const CARD_SIZE: usize = 0x80000;
/// The header, two directories and two block maps come first.
const FIRST_DATA_BLOCK: u16 = 5;
const DATA_BLOCKS: u16 = (CARD_SIZE / BLOCK) as u16 - FIRST_DATA_BLOCK;
const DIRECTORIES: [usize; 2] = [BLOCK, 2 * BLOCK];
const BLOCK_MAPS: [usize; 2] = [3 * BLOCK, 4 * BLOCK];
const ENTRY_SIZE: usize = 0x40;
const ENTRIES: usize = 127;
/// Where a directory entry keeps its first block and its block count.
const FIRST_BLOCK_AT: usize = 0x36;
const BLOCK_COUNT_AT: usize = 0x38;
/// The block-map field holding the free block count, the last block
/// allocated, and the first block's link.
const FREE_AT: usize = 6;
const LAST_ALLOCATED_AT: usize = 8;
const LINKS_AT: usize = 0x0A;
/// Nintendont's window: what it writes to every 64 KiB of a new card.
const WINDOW: usize = 0x10000;
/// SRAM bias Nintendont records (PatchCodes.h).
const SRAM_BIAS: u32 = 0x17CA_2A85;
/// The language RVLoader passes Nintendont unless a game sets one:
/// `NIN_LAN_AUTO`.
const SRAM_LANGUAGE: u32 = 0xFFFF_FFFF;

fn get_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

/// The card's checksum of `bytes` and of their complement, over big-endian
/// u16 words; 0xFFFF becomes 0.
fn checksums(bytes: &[u8]) -> (u16, u16) {
    let (mut sum, mut inverted) = (0u16, 0u16);
    for &word in bytes.as_chunks::<2>().0 {
        let word = u16::from_be_bytes(word);
        sum = sum.wrapping_add(word);
        inverted = inverted.wrapping_add(word ^ 0xFFFF);
    }
    let zeroed = |value| if value == 0xFFFF { 0 } else { value };
    (zeroed(sum), zeroed(inverted))
}

/// Recomputes the checksums of both directories and both block maps.
fn seal(card: &mut [u8]) {
    for start in DIRECTORIES {
        let (sum, inverted) = checksums(&card[start..start + 0x1FFC]);
        put_u16(card, start + 0x1FFC, sum);
        put_u16(card, start + 0x1FFE, inverted);
    }
    for start in BLOCK_MAPS {
        let (sum, inverted) = checksums(&card[start + 4..start + BLOCK]);
        put_u16(card, start, sum);
        put_u16(card, start + 2, inverted);
    }
}

/// One `.gci` file: a directory entry, then the save's blocks.
struct Gci<'a> {
    entry: &'a [u8],
    blocks: &'a [u8],
}

impl<'a> Gci<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            bytes.len() > ENTRY_SIZE,
            "a .gci file is longer than its 64-byte header"
        );
        let (entry, blocks) = bytes.split_at(ENTRY_SIZE);
        let count = usize::from(get_u16(entry, BLOCK_COUNT_AT));
        ensure!(
            count > 0 && blocks.len() == count * BLOCK,
            "the .gci file holds {} bytes after its header, not the {count} blocks it lists",
            blocks.len()
        );
        Ok(Self { entry, blocks })
    }

    /// The game code, maker code and file name, which tell saves apart.
    fn identity(entry: &[u8]) -> (&[u8], &[u8]) {
        (&entry[0..6], &entry[8..0x28])
    }

    fn name(&self) -> String {
        let name = &self.entry[8..0x28];
        let name = &name[..name
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(name.len())];
        format!(
            "{}/{}",
            String::from_utf8_lossy(&self.entry[0..4]),
            String::from_utf8_lossy(name)
        )
    }
}

/// A GameCube memory card image.
#[derive(Clone, PartialEq, Eq)]
pub struct MemoryCard(Vec<u8>);

impl fmt::Debug for MemoryCard {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "MemoryCard({} files)", self.files().count())
    }
}

impl MemoryCard {
    /// The blank card Nintendont makes for the game.
    pub fn nintendont(game: &GcGameId) -> Self {
        let mut window = vec![0u8; WINDOW];
        window[..3 * BLOCK].fill(0xFF);
        // Header: formatted at time 0 in slot A, so its serial is zero.
        window[..0x0C].fill(0);
        window[0x0C..0x14].fill(0);
        window[0x14..0x18].copy_from_slice(&SRAM_BIAS.to_be_bytes());
        window[0x18..0x1C].copy_from_slice(&SRAM_LANGUAGE.to_be_bytes());
        let japanese = game.is_japanese();
        window[0x1C..0x20].copy_from_slice(&u32::from(japanese).wrapping_mul(2).to_be_bytes());
        put_u16(&mut window, 0x20, 0);
        put_u16(&mut window, 0x22, (CARD_SIZE >> 17) as u16);
        put_u16(&mut window, 0x24, u16::from(japanese));
        let (sum, inverted) = checksums(&window[..0x1FC]);
        put_u16(&mut window, 0x1FC, sum);
        put_u16(&mut window, 0x1FE, inverted);
        for (counter, start) in DIRECTORIES.into_iter().enumerate() {
            put_u16(&mut window, start + 0x1FFA, counter as u16);
        }
        for (counter, start) in BLOCK_MAPS.into_iter().enumerate() {
            put_u16(&mut window, start + 4, counter as u16);
            put_u16(&mut window, start + FREE_AT, DATA_BLOCKS);
            put_u16(&mut window, start + LAST_ALLOCATED_AT, FIRST_DATA_BLOCK - 1);
        }
        seal(&mut window);
        Self(window.repeat(CARD_SIZE / WINDOW))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// The directory entries in use.
    fn files(&self) -> impl Iterator<Item = &[u8]> {
        let directory = &self.0[DIRECTORIES[0]..DIRECTORIES[0] + ENTRIES * ENTRY_SIZE];
        (directory.as_chunks::<ENTRY_SIZE>().0.iter())
            .map(|entry| &entry[..])
            .filter(|entry| entry[..4] != [0xFF; 4])
    }

    /// Adds a `.gci` save in the next free blocks, in both copies of the
    /// directory and block map.
    fn insert(&mut self, gci: &Gci<'_>) -> Result<()> {
        let name = gci.name();
        ensure!(
            !(self.files()).any(|entry| Gci::identity(entry) == Gci::identity(gci.entry)),
            "{name} is on the card twice"
        );
        let slot = (0..ENTRIES)
            .find(|&slot| {
                let at = DIRECTORIES[0] + slot * ENTRY_SIZE;
                self.0[at..at + 4] == [0xFF; 4]
            })
            .with_context(|| {
                format!("{name} does not fit: the card holds {ENTRIES} files at most")
            })?;
        let count = (gci.blocks.len() / BLOCK) as u16;
        let map = BLOCK_MAPS[0];
        let free = get_u16(&self.0, map + FREE_AT);
        ensure!(
            count <= free,
            "{name} needs {count} blocks, and the card has {free} of its {DATA_BLOCKS} left"
        );
        let first = get_u16(&self.0, map + LAST_ALLOCATED_AT) + 1;
        let last = first + count - 1;
        let start = usize::from(first) * BLOCK;
        self.0[start..start + gci.blocks.len()].copy_from_slice(gci.blocks);
        let mut entry = gci.entry.to_vec();
        put_u16(&mut entry, FIRST_BLOCK_AT, first);
        for directory in DIRECTORIES {
            let at = directory + slot * ENTRY_SIZE;
            self.0[at..at + ENTRY_SIZE].copy_from_slice(&entry);
        }
        for map in BLOCK_MAPS {
            for block in first..=last {
                let next = if block == last { 0xFFFF } else { block + 1 };
                put_u16(
                    &mut self.0,
                    map + LINKS_AT + 2 * usize::from(block - FIRST_DATA_BLOCK),
                    next,
                );
            }
            put_u16(&mut self.0, map + FREE_AT, free - count);
            put_u16(&mut self.0, map + LAST_ALLOCATED_AT, last);
        }
        seal(&mut self.0);
        Ok(())
    }

    /// The saves on the card, as `.gci` files, following each one's blocks.
    #[cfg(test)]
    pub(crate) fn gci_files(&self) -> Vec<Vec<u8>> {
        (self.files())
            .map(|entry| {
                let mut gci = entry.to_vec();
                let mut block = get_u16(entry, FIRST_BLOCK_AT);
                for _ in 0..get_u16(entry, BLOCK_COUNT_AT) {
                    let start = usize::from(block) * BLOCK;
                    gci.extend_from_slice(&self.0[start..start + BLOCK]);
                    let link = BLOCK_MAPS[1] + LINKS_AT + 2 * usize::from(block - FIRST_DATA_BLOCK);
                    block = get_u16(&self.0, link);
                }
                gci
            })
            .collect()
    }
}

/// GameCube saves as a recipe gives them: each game's `.gci` files.
type GciLists = BTreeMap<GcGameId, Vec<Pinned>>;

/// Memory cards built from `.gci` saves, keyed by the game's four-character
/// ID. Each game gets its own card, holding the files listed for it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(try_from = "GciLists")]
#[schemars(with = "GciLists", extend("minProperties" = 1))]
pub struct GcCards(BTreeMap<GcGameId, MemoryCard>);

impl GcCards {
    pub fn iter(&self) -> impl Iterator<Item = (&GcGameId, &MemoryCard)> {
        self.0.iter()
    }
}

impl TryFrom<GciLists> for GcCards {
    type Error = anyhow::Error;

    fn try_from(lists: GciLists) -> Result<Self> {
        ensure!(!lists.is_empty(), "list at least one game");
        (lists.into_iter())
            .map(|(game, files)| {
                // Serde shows only an error's message: keep its causes in it.
                let card = card(&game, files)
                    .map_err(|error| anyhow::anyhow!("card {game}: {error:#}"))?;
                Ok((game, card))
            })
            .collect::<Result<_>>()
            .map(Self)
    }
}

fn card(game: &GcGameId, files: Vec<Pinned>) -> Result<MemoryCard> {
    ensure!(!files.is_empty(), "list at least one .gci file");
    let mut card = MemoryCard::nintendont(game);
    for (index, file) in files.into_iter().enumerate() {
        let bytes = file.read()?;
        let gci = Gci::parse(&bytes).with_context(|| format!(".gci file {}", index + 1))?;
        card.insert(&gci)?;
    }
    Ok(card)
}

/// Builds a card from `.gci` files already in memory.
pub(crate) fn card_of(game: &GcGameId, files: &[&[u8]]) -> Result<MemoryCard> {
    ensure!(!files.is_empty(), "list at least one .gci file");
    let mut card = MemoryCard::nintendont(game);
    for (index, bytes) in files.iter().enumerate() {
        let gci = Gci::parse(bytes).with_context(|| format!(".gci file {}", index + 1))?;
        card.insert(&gci)?;
    }
    Ok(card)
}
