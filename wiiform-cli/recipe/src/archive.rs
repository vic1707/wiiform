// SPDX-License-Identifier: GPL-3.0-or-later
//! The files of a zip or RAR archive: on disk for device files, in memory for
//! the small releases read whole.
use std::{
    cell::RefCell,
    collections::HashSet,
    fs::File,
    io::{self, Cursor, Read, Seek, Write},
    path::Path,
    rc::Rc,
};

use anyhow::{Context, Result, bail, ensure};

use crate::{blob::Blob, source::Pending};

/// The archive formats read, told apart by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Zip,
    /// Any RAR version, from RAR 1.3 to RAR 7.
    Rar,
}

impl Format {
    /// Anything that does not start as a RAR archive is read as a zip, which
    /// may itself start with other data (a self-extracting stub).
    fn of(head: &[u8]) -> Self {
        if rars::ArchiveReader::detect(head).is_ok() {
            Self::Rar
        } else {
            Self::Zip
        }
    }

    fn of_file(path: &Path) -> Result<Self> {
        let mut head = Vec::with_capacity(16);
        (File::open(path).with_context(|| format!("cannot open {}", path.display()))?)
            .take(16)
            .read_to_end(&mut head)?;
        Ok(Self::of(&head))
    }
}

/// The archive on disk, as files read from it when copied. A RAR archive is
/// unpacked into the store instead: its files may depend on each other (a
/// "solid" archive), so one cannot be read on its own.
pub(crate) fn members(archive: &Path) -> Result<Vec<(String, Blob)>> {
    match Format::of_file(archive)? {
        Format::Zip => {
            let file = File::open(archive)
                .with_context(|| format!("cannot open {}", archive.display()))?;
            let mut zip = zip_archive(file)?;
            Ok(zip_list(&mut zip)?
                .into_iter()
                .map(|listed| {
                    let blob = Blob::Member {
                        archive: archive.to_owned(),
                        index: listed.index,
                        size: listed.size,
                    };
                    (listed.name, blob)
                })
                .collect())
        }
        Format::Rar => {
            let rar = rars::ArchiveReader::read_path(archive).context(NOT_AN_ARCHIVE)?;
            rar_files(&rar, |_| true, Pending::create)?
                .into_iter()
                .map(|(name, pending)| Ok((name, Blob::file(pending.finish(None)?)?)))
                .collect()
        }
    }
}

/// The archive's files held in memory, for the small releases read whole.
pub(crate) fn files(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    files_where(bytes, |_| true)
}

/// The archive's file at `path`, as the archive lists it.
pub(crate) fn member(bytes: &[u8], path: &str) -> Result<Vec<u8>> {
    let found = files_where(bytes, |name| name == path)?;
    let [(_, contents)] = <[_; 1]>::try_from(found).ok().with_context(|| {
        format!("the archive holds no file {path}: give its path as the archive lists it")
    })?;
    ensure!(!contents.is_empty(), "the archive's {path} is empty");
    Ok(contents)
}

/// The archive's files whose path `keep` accepts, held in memory.
pub(crate) fn files_where(
    bytes: &[u8],
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<(String, Vec<u8>)>> {
    match Format::of(bytes) {
        Format::Zip => {
            let mut zip = zip_archive(Cursor::new(bytes))?;
            let mut files = Vec::new();
            for listed in zip_list(&mut zip)?
                .into_iter()
                .filter(|listed| keep(&listed.name))
            {
                let mut contents = Vec::with_capacity(listed.size as usize);
                zip.by_index(listed.index)?.read_to_end(&mut contents)?;
                files.push((listed.name, contents));
            }
            Ok(files)
        }
        Format::Rar => {
            let rar = rars::ArchiveReader::read(bytes).context(NOT_AN_ARCHIVE)?;
            rar_files(&rar, keep, || Ok(Vec::new()))
        }
    }
}

const NOT_AN_ARCHIVE: &str = "expected a zip or RAR archive";

/// The paths an archive holds, checked as they are listed: each once, and at
/// least one. Directories are implied by the paths; macOS metadata
/// (`__MACOSX/`, `._*`) is left out.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    /// Whether the file is kept rather than left out as macOS metadata.
    fn add(&mut self, name: &str) -> Result<bool> {
        let base = name.rsplit('/').next().unwrap_or_default();
        if name.starts_with("__MACOSX/") || base.starts_with("._") {
            return Ok(false);
        }
        ensure!(
            self.0.insert(name.to_owned()),
            "the archive lists {name} twice"
        );
        Ok(true)
    }

    fn finish(self) -> Result<HashSet<String>> {
        ensure!(!self.0.is_empty(), "the archive holds no files");
        Ok(self.0)
    }
}

/// One file of a zip archive: its path inside it, its index and its size.
struct Listed {
    name: String,
    index: usize,
    size: u64,
}

fn zip_archive<R: Read + Seek>(reader: R) -> Result<zip::ZipArchive<R>> {
    zip::ZipArchive::new(reader).context(NOT_AN_ARCHIVE)
}

fn zip_list<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Result<Vec<Listed>> {
    let mut files = Vec::new();
    let mut names = Names::default();
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let name = entry.name()?.into_owned();
        if entry.is_dir() {
            continue;
        }
        ensure!(
            entry.is_file() && !entry.is_symlink(),
            "archive entry {name} is not a regular file"
        );
        if names.add(&name)? {
            let size = entry.size();
            files.push(Listed { name, index, size });
        }
    }
    names.finish()?;
    Ok(files)
}

/// A RAR member's path, with `/` between folders: RAR 1.3 to 4 archives made
/// on DOS or Windows store `\`.
fn rar_name(raw: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(raw).with_context(|| {
        format!(
            "RAR entry {} has a name that is not UTF-8",
            raw.escape_ascii()
        )
    })?;
    Ok(name.replace('\\', "/"))
}

/// Unpacks the RAR archive's files whose path `keep` accepts, each into a
/// writer from `open`. Encrypted, linked and multi-volume members are refused.
fn rar_files<W: Write + 'static>(
    rar: &rars::Archive,
    keep: impl Fn(&str) -> bool,
    mut open: impl FnMut() -> Result<W>,
) -> Result<Vec<(String, W)>> {
    let mut names = Names::default();
    let mut kept = HashSet::new();
    for member in rar.members() {
        let meta = &member.meta;
        let name = rar_name(meta.name_bytes())?;
        if meta.is_directory {
            continue;
        }
        ensure!(!meta.is_encrypted, "RAR entry {name} is encrypted");
        ensure!(
            !meta.is_redirection,
            "archive entry {name} is not a regular file"
        );
        ensure!(
            !meta.is_split_before && !meta.is_split_after,
            "RAR entry {name} spans several volumes, which are not supported"
        );
        if names.add(&name)? && keep(&name) {
            kept.insert(name);
        }
    }
    names.finish()?;
    // The writers are handed to the decoder and dropped by it; each is shared
    // so it can be taken back once everything is unpacked.
    let mut files: Vec<(String, Rc<RefCell<W>>)> = Vec::new();
    let failed = |error: anyhow::Error| rars::Error::from(io::Error::other(format!("{error:#}")));
    rar.extract_to(None, |meta| -> rars::Result<Box<dyn Write>> {
        let name = rar_name(meta.name_bytes()).map_err(failed)?;
        if meta.is_directory || !kept.contains(&name) {
            return Ok(Box::new(io::sink()));
        }
        let writer = Rc::new(RefCell::new(open().map_err(failed)?));
        files.push((name, Rc::clone(&writer)));
        Ok(Box::new(Shared(writer)))
    })
    .context("cannot unpack the RAR archive")?;
    ensure!(
        files.len() == kept.len(),
        "the RAR archive unpacked {} of its {} files",
        files.len(),
        kept.len()
    );
    (files.into_iter())
        .map(|(name, writer)| match Rc::try_unwrap(writer) {
            Ok(writer) => Ok((name, writer.into_inner())),
            Err(_) => bail!("RAR entry {name} is still being unpacked"),
        })
        .collect()
}

/// A writer the RAR decoder writes through while the archive reader keeps it.
struct Shared<W>(Rc<RefCell<W>>);

impl<W: Write> Write for Shared<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().flush()
    }
}
