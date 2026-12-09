// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a recipe gets a file from, shared by WADs and device files.
use std::{
    cell::RefCell,
    fmt,
    fs::{self, File},
    io::{Read, Write},
    ops::RangeInclusive,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer};

use crate::{
    archive,
    blob::Hashed,
    device::Collisions,
    files::open_regular_file,
    github::{self, BlobCheck},
    read_bounded,
    wad::{Sha256, download, fetch},
};

const NEEDS_SHA256: &str =
    "sha256 is required for a url, and for a GitHub release asset whose release states none";
const MISMATCH: &str = "file does not match its SHA-256";

/// Largest file read into memory: a NAND's size. Device files are staged on disk
/// instead and have no bound of their own.
pub(crate) const MEMORY_BOUNDS: RangeInclusive<usize> = 1..=0x2100_0000;

#[derive(Default)]
struct Scope {
    /// Directory of the recipe being read; its relative paths start there.
    directory: PathBuf,
    /// Where verified downloads wait, by SHA-256.
    store: Option<PathBuf>,
    /// What happens when device entries collide.
    collisions: Collisions,
}

thread_local! {
    static SCOPE: RefCell<Scope> = RefCell::new(Scope::default());
}

/// Runs `read` with relative paths resolved against `directory`, downloads kept
/// in `store`, and device collisions settled by `collisions`.
pub(crate) fn relative_to<T>(
    directory: PathBuf,
    store: PathBuf,
    collisions: Collisions,
    read: impl FnOnce() -> T,
) -> T {
    let previous = SCOPE.replace(Scope {
        directory,
        store: Some(store),
        collisions,
    });
    let result = read();
    SCOPE.set(previous);
    result
}

/// Where a recipe gets a file from.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    /// Local path, relative to the recipe.
    Path(PathBuf),
    /// HTTPS URL of the raw file.
    Url(String),
    /// The file itself, base64-encoded.
    Inline(
        #[serde(deserialize_with = "base64")]
        #[schemars(with = "String", extend("contentEncoding" = "base64"))]
        Vec<u8>,
    ),
    /// The file xz-compressed, then base64-encoded. Its sha256 is the
    /// decompressed file's.
    InlineXz(
        #[serde(deserialize_with = "base64")]
        #[schemars(with = "String", extend("contentEncoding" = "base64"))]
        Vec<u8>,
    ),
    /// An asset of a tagged GitHub release.
    Github(github::Asset),
    /// A file of a GitHub repository at a commit. The download is checked
    /// against the file the commit records, so sha256 is optional.
    GithubFile(github::RepoFile),
}

/// The source as the recipe names it, to say which entry an error or notice is
/// about. An inline file shows the start of its base64, which a search of the
/// recipe finds.
impl fmt::Display for Source {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Path(path) => write!(formatter, "path {}", path.display()),
            Self::Url(url) => write!(formatter, "url {url}"),
            Self::Inline(bytes) => write!(formatter, "inline {}", Shown(bytes)),
            Self::InlineXz(bytes) => write!(formatter, "inline_xz {}", Shown(bytes)),
            Self::Github(asset) => write!(
                formatter,
                "github {} {} {}",
                asset.repo, asset.tag, asset.asset
            ),
            Self::GithubFile(file) => write!(
                formatter,
                "github_file {} {} {}",
                file.repo, file.commit, file.path
            ),
        }
    }
}

/// The start of an inline file's base64, as the recipe spells it.
struct Shown<'a>(&'a [u8]);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        // Nine bytes are twelve base64 characters, with no padding.
        let shown = STANDARD.encode(&self.0[..self.0.len().min(9)]);
        let more = if self.0.len() > 9 { "…" } else { "" };
        write!(formatter, "{shown}{more}")
    }
}

/// A file from one source, with its SHA-256 where the source needs one, or
/// one file of the archive it names.
#[derive(Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = crate::schema::sha256_for_url)]
pub(crate) struct Pinned {
    #[serde(flatten)]
    source: Source,
    /// SHA-256 of the exact file, checked when given. Required for a url, and
    /// for a GitHub release asset whose release states none.
    sha256: Option<Sha256>,
    /// The file to take from the archive (zip or RAR) the source names, by its
    /// path in the archive, such as `uneoboot.dol`. `sha256` is then the
    /// archive's.
    member: Option<String>,
    // Serde cannot reject unknown keys next to flattened fields; they land here.
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
}

impl Pinned {
    pub(crate) fn read(self) -> Result<Vec<u8>> {
        if let Some(key) = self.unknown.keys().next() {
            bail!("unknown field `{key}`");
        }
        let bytes = self.source.read_checked(self.sha256, MEMORY_BOUNDS)?;
        match self.member {
            Some(member) => archive::member(&bytes, &member),
            None => Ok(bytes),
        }
    }
}

/// A file's bytes, and the SHA-256 its publisher states for them, if any.
pub(crate) struct Fetched {
    pub bytes: Vec<u8>,
    pub published_sha256: Option<Sha256>,
}

impl Source {
    /// A command-line file: a URL, or the path of an existing file.
    pub(crate) fn from_command_line(input: std::path::PathBuf) -> Result<Self> {
        Ok(match input.to_str().filter(|value| value.contains("://")) {
            Some(url) => Self::Url(url.to_owned()),
            None => Self::Path(crate::ResolvedPath::try_from(input)?.as_ref().to_owned()),
        })
    }

    /// Whether the recipe holds the file or names it on this machine. Its
    /// bytes are then whatever the recipe's author put there, so a SHA-256 is
    /// only checked when given.
    fn is_local(&self) -> bool {
        matches!(self, Self::Path(_) | Self::Inline(_) | Self::InlineXz(_))
    }

    /// Reads the file into memory, refusing one whose size is outside
    /// `bounds`, and checks it against the SHA-256 it must have.
    pub(crate) fn read_checked(
        self,
        sha256: Option<Sha256>,
        bounds: RangeInclusive<usize>,
    ) -> Result<Vec<u8>> {
        let local = self.is_local();
        // Nothing but the recipe could vouch for a URL: refuse before downloading.
        ensure!(
            sha256.is_some() || !matches!(self, Self::Url(_)),
            NEEDS_SHA256
        );
        let fetched = self.read(bounds)?;
        if let Some(expected) = expected_sha256(sha256, fetched.published_sha256, local)? {
            ensure!(Sha256::of(&fetched.bytes) == expected, MISMATCH);
        }
        Ok(fetched.bytes)
    }

    /// Reads the file into memory, refusing one whose size is outside `bounds`.
    pub(crate) fn read(self, bounds: RangeInclusive<usize>) -> Result<Fetched> {
        let (bytes, published_sha256) = match self {
            Self::Path(path) => {
                let path = SCOPE.with_borrow(|context| context.directory.join(path));
                (read_bounded(&path, bounds.clone())?, None)
            }
            Self::Url(url) => {
                let bytes =
                    fetch(&url, *bounds.end()).with_context(|| format!("cannot download {url}"))?;
                (bytes, None)
            }
            Self::Inline(bytes) => (bytes, None),
            Self::InlineXz(compressed) => {
                let mut bytes = Vec::new();
                unxz(&compressed, &mut bytes, *bounds.end() as u64)?;
                (bytes, None)
            }
            Self::Github(asset) => {
                let release = asset.find()?;
                let bytes = fetch(&release.url, *bounds.end())
                    .with_context(|| format!("cannot download {}", release.url))?;
                (bytes, release.sha256)
            }
            // The commit vouches for the file, as a release's digest does.
            Self::GithubFile(file) => {
                let expected = file.find()?;
                let url = file.url()?;
                let bytes =
                    fetch(&url, *bounds.end()).with_context(|| format!("cannot download {url}"))?;
                let mut check = BlobCheck::new(std::io::sink(), expected);
                check.write_all(&bytes)?;
                check
                    .finish()
                    .with_context(|| format!("cannot download {url}"))?;
                let sha256 = Sha256::of(&bytes);
                (bytes, Some(sha256))
            }
        };
        ensure!(
            bounds.contains(&bytes.len()),
            "file has an unsupported size"
        );
        Ok(Fetched {
            bytes,
            published_sha256,
        })
    }

    /// Puts the file on disk, verified, and returns its path. A local file stays
    /// where it is; anything else is stored under its SHA-256, so a file already
    /// there is not downloaded again.
    pub(crate) fn stage(self, sha256: Option<Sha256>) -> Result<PathBuf> {
        match self {
            Self::Path(path) => {
                let path = SCOPE.with_borrow(|context| context.directory.join(path));
                let (mut file, _) = open_regular_file(&path)?;
                if let Some(expected) = sha256 {
                    let mut hashed = Hashed::new(std::io::sink());
                    std::io::copy(&mut file, &mut hashed)
                        .with_context(|| format!("cannot read {}", path.display()))?;
                    ensure!(hashed.finish().1 == expected, MISMATCH);
                }
                Ok(path)
            }
            Self::Url(url) => {
                let expected = sha256.context(NEEDS_SHA256)?;
                store(expected, |out| download(&url, out))
                    .with_context(|| format!("cannot download {url}"))
            }
            Self::Inline(bytes) => match sha256 {
                Some(expected) => store(expected, |out| Ok(out.write_all(&bytes)?)),
                None => store_bytes(&bytes),
            },
            Self::InlineXz(compressed) => match sha256 {
                Some(expected) => store(expected, |out| unxz(&compressed, out, u64::MAX)),
                None => {
                    let mut pending = Pending::create()?;
                    unxz(&compressed, &mut pending, u64::MAX)?;
                    pending.finish(None)
                }
            },
            Self::Github(asset) => {
                let release = asset.find()?;
                let expected =
                    expected_sha256(sha256, release.sha256, false)?.context(NEEDS_SHA256)?;
                store(expected, |out| download(&release.url, out))
                    .with_context(|| format!("cannot download {}", release.url))
            }
            Self::GithubFile(file) => {
                let expected = file.find()?;
                let url = file.url()?;
                let checked = |out: &mut Pending| -> Result<()> {
                    let mut check = BlobCheck::new(out, expected.clone());
                    download(&url, &mut check)?;
                    check.finish()?;
                    Ok(())
                };
                // With no SHA-256 to look the file up by, it is downloaded each time.
                match sha256 {
                    Some(sha256) => match stored(sha256)? {
                        // Another source may have stored it: it must be the commit's file too.
                        Some(path) => {
                            let mut check = BlobCheck::new(std::io::sink(), expected.clone());
                            let mut copy = File::open(&path)
                                .with_context(|| format!("cannot read {}", path.display()))?;
                            std::io::copy(&mut copy, &mut check)?;
                            check.finish().context(
                                "the stored file with the recipe's SHA-256 is not the one the commit records",
                            )?;
                            Ok(path)
                        }
                        None => store(sha256, checked),
                    },
                    None => {
                        let mut pending = Pending::create()?;
                        checked(&mut pending)?;
                        pending.finish(None)
                    }
                }
                .with_context(|| format!("cannot download {url}"))
            }
        }
    }
}

/// Largest xz dictionary accepted, as for seeds.
const XZ_MEMORY_KIB: u32 = 128 * 1024;

/// Decompresses one whole xz stream into `out`, refusing more than `limit`
/// bytes or anything after the stream.
fn unxz(compressed: &[u8], out: &mut impl Write, limit: u64) -> Result<()> {
    let mut decoder = lzma_rust2::XzReader::new_mem_limit(compressed, false, XZ_MEMORY_KIB);
    let written = std::io::copy(&mut (&mut decoder).take(limit.saturating_add(1)), out)
        .context("cannot decompress the inline_xz file")?;
    ensure!(written <= limit, "file has an unsupported size");
    ensure!(
        decoder.into_inner().is_empty(),
        "the inline_xz file has bytes after its xz stream"
    );
    Ok(())
}

/// The SHA-256 a file must have: the recipe's, which must agree with the one its
/// release states, if the release states one. Only a `local` file may have
/// none. A cached copy is only checked against this, so a disagreement is
/// refused before any copy is looked up.
fn expected_sha256(
    given: Option<Sha256>,
    published: Option<Sha256>,
    local: bool,
) -> Result<Option<Sha256>> {
    match (given, published) {
        (Some(given), Some(published)) => {
            ensure!(
                given == published,
                "the recipe's SHA-256 differs from the file GitHub publishes"
            );
            Ok(Some(given))
        }
        (None, None) => {
            ensure!(local, NEEDS_SHA256);
            Ok(None)
        }
        (given, published) => Ok(given.or(published)),
    }
}

/// What happens when device entries collide, as the recipe was read.
pub(crate) fn collisions() -> Collisions {
    SCOPE.with_borrow(|scope| scope.collisions)
}

/// Puts generated bytes in the store under their SHA-256 and returns the path.
pub(crate) fn store_bytes(bytes: &[u8]) -> Result<PathBuf> {
    store(Sha256::of(bytes), |out| Ok(out.write_all(bytes)?))
}

/// The recipe's store directory, created if needed.
fn store_directory() -> Result<PathBuf> {
    let store = SCOPE
        .with_borrow(|context| context.store.clone())
        .context("no directory is set for downloads")?;
    fs::create_dir_all(&store).with_context(|| format!("cannot create {}", store.display()))?;
    Ok(store)
}

/// A file's name in the store: its SHA-256 in hex.
fn stored_name(sha256: Sha256) -> String {
    sha256.0.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The file stored under `sha256`, if one is.
fn stored(sha256: Sha256) -> Result<Option<PathBuf>> {
    let target = store_directory()?.join(stored_name(sha256));
    Ok(target.is_file().then_some(target))
}

/// Writes a file under its SHA-256 in the store, unless it is already there.
fn store(expected: Sha256, write: impl FnOnce(&mut Pending) -> Result<()>) -> Result<PathBuf> {
    if let Some(target) = stored(expected)? {
        return Ok(target);
    }
    let mut pending = Pending::create()?;
    write(&mut pending)?;
    pending.finish(Some(expected))
}

/// A file being written to the store. The bytes go to a partial file first, so
/// an interrupted write leaves nothing under the name a later build would
/// trust; the partial file is removed unless the write is finished.
pub(crate) struct Pending {
    /// Taken when the file is finished.
    hashed: Option<Hashed<File>>,
    partial: PathBuf,
    stored: bool,
}

impl Pending {
    pub(crate) fn create() -> Result<Self> {
        // Each write has its own partial file, so concurrent writes of one file do not share it.
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let writes = WRITES.fetch_add(1, Ordering::Relaxed);
        let partial = store_directory()?.join(format!(".partial-{}-{writes}", std::process::id()));
        let file = File::create(&partial)
            .with_context(|| format!("cannot create {}", partial.display()))?;
        Ok(Self {
            hashed: Some(Hashed::new(file)),
            partial,
            stored: false,
        })
    }

    /// Stores the file under its SHA-256, which must be `expected` when given,
    /// and returns its path.
    pub(crate) fn finish(mut self, expected: Option<Sha256>) -> Result<PathBuf> {
        let (file, actual) = (self.hashed.take())
            .context("the file is already stored")?
            .finish();
        ensure!(expected.is_none_or(|expected| expected == actual), MISMATCH);
        file.sync_all()?;
        let target = store_directory()?.join(stored_name(actual));
        fs::rename(&self.partial, &target)
            .with_context(|| format!("cannot store {}", target.display()))?;
        self.stored = true;
        Ok(target)
    }
}

impl Write for Pending {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        match &mut self.hashed {
            Some(hashed) => hashed.write(buffer),
            None => Err(std::io::Error::other("the file is already stored")),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.hashed.as_mut().map_or(Ok(()), Hashed::flush)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.stored {
            let _ = fs::remove_file(&self.partial);
        }
    }
}

pub(crate) fn base64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let compact: String = text.split_ascii_whitespace().collect();
    STANDARD.decode(compact).map_err(serde::de::Error::custom)
}
