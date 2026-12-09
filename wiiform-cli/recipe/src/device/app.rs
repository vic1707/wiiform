// SPDX-License-Identifier: GPL-3.0-or-later
//! A Homebrew Channel app: the folder apps/<name>/.
use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, de::IgnoredAny};

mod folder;

use self::folder::Folder;
use super::CardPath;
use crate::archive;
use crate::{blob::Blob, github, source::Source, wad::Sha256};

/// What an app is made of: an archive (one source) or loose files.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Content {
    /// Local archive, relative to the recipe.
    Path(PathBuf),
    /// HTTPS URL of the archive.
    Url(String),
    /// The archive itself, base64-encoded.
    Inline(
        #[serde(deserialize_with = "crate::source::base64")]
        #[schemars(with = "String", extend("contentEncoding" = "base64"))]
        Vec<u8>,
    ),
    /// The archive xz-compressed, then base64-encoded; sha256 is the
    /// decompressed archive's.
    InlineXz(
        #[serde(deserialize_with = "crate::source::base64")]
        #[schemars(with = "String", extend("contentEncoding" = "base64"))]
        Vec<u8>,
    ),
    /// An archive attached to a tagged GitHub release.
    Github(github::Asset),
    /// An archive in a GitHub repository at a commit; sha256 is optional.
    GithubFile(github::RepoFile),
    /// Loose files instead of an archive, by path inside the app folder.
    Files(BTreeMap<String, LooseFile>),
}

/// One loose file of an app.
#[derive(Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = crate::schema::sha256_for_url)]
struct LooseFile {
    #[serde(flatten)]
    source: Source,
    /// SHA-256 of the exact file, checked when given. Required for a url, and
    /// for a GitHub release asset whose release states none.
    sha256: Option<Sha256>,
    // Serde cannot reject unknown keys next to flattened fields; they land here.
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: BTreeMap<String, IgnoredAny>,
}

/// A Homebrew Channel app. From an archive, its folder holding boot.dol or
/// boot.elf becomes apps/<name>/, unless `folder` names another.
#[derive(Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = crate::schema::sha256_for_url)]
pub(super) struct App {
    #[serde(flatten)]
    content: Content,
    /// SHA-256 of the exact archive, checked when given. Required for a url,
    /// and for a GitHub release asset whose release states none.
    sha256: Option<Sha256>,
    /// The archive folder that becomes the app's folder, for an archive holding
    /// several apps or more than one. Without it, the archive must hold exactly
    /// one folder with boot.dol or boot.elf, and nothing outside it.
    folder: Option<Folder>,
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: BTreeMap<String, IgnoredAny>,
}

impl App {
    /// The app's files on the device.
    pub(super) fn files(self, name: &str) -> Result<Vec<(CardPath, Blob)>> {
        if let Some(key) = self.unknown.keys().next() {
            bail!("unknown field `{key}`");
        }
        let folder = CardPath::try_from(format!("apps/{name}"))?;
        ensure!(
            folder.to_string().matches('/').count() == 2,
            "app name {name} must be a single folder name"
        );
        let source = match self.content {
            Content::Files(files) => {
                ensure!(
                    self.sha256.is_none() && self.folder.is_none(),
                    "`files` takes no sha256 or folder: give sha256 per file"
                );
                return with_boot_file(&folder, loose(&folder, files)?);
            }
            Content::Path(path) => Source::Path(path),
            Content::Url(url) => Source::Url(url),
            Content::Inline(bytes) => Source::Inline(bytes),
            Content::InlineXz(bytes) => Source::InlineXz(bytes),
            Content::Github(asset) => Source::Github(asset),
            Content::GithubFile(file) => Source::GithubFile(file),
        };
        let archive = source.stage(self.sha256)?;
        let files = archive::members(&archive)?;
        let placed = match self.folder {
            Some(chosen) => chosen.place(files, &folder)?,
            None => app_folder(files, &folder)?,
        };
        with_boot_file(&folder, placed)
    }
}

fn loose(folder: &CardPath, files: BTreeMap<String, LooseFile>) -> Result<Vec<(CardPath, Blob)>> {
    (files.into_iter())
        .map(|(name, file)| {
            if let Some(key) = file.unknown.keys().next() {
                bail!("{name}: unknown field `{key}`");
            }
            let path = file
                .source
                .stage(file.sha256)
                .with_context(|| name.clone())?;
            Ok((folder.join(&name)?, Blob::file(path)?))
        })
        .collect()
}

fn is_boot_file(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or_default().to_lowercase();
    base == "boot.dol" || base == "boot.elf"
}

/// Moves the archive's one folder holding boot.dol or boot.elf to `folder`.
fn app_folder<T>(files: Vec<(String, T)>, folder: &CardPath) -> Result<Vec<(CardPath, T)>> {
    let mut roots: Vec<String> = (files.iter())
        .filter(|(name, _)| is_boot_file(name))
        .map(|(name, _)| {
            name.rsplit_once('/')
                .map_or(String::new(), |(parent, _)| format!("{parent}/"))
        })
        .collect();
    roots.sort();
    roots.dedup();
    let root = match roots.as_slice() {
        [root] => root.clone(),
        [] => bail!("the archive holds no boot.dol or boot.elf"),
        _ => bail!(
            "the archive holds several app folders ({}): choose one with folder",
            roots.join(", ")
        ),
    };
    (files.into_iter())
        .map(|(name, payload)| match name.strip_prefix(&root) {
            Some(relative) => Ok((folder.join(relative)?, payload)),
            None => bail!("{name} is outside the app folder {root}: choose the folder with folder, or list the archive under bundles"),
        })
        .collect()
}

fn with_boot_file<T>(folder: &CardPath, files: Vec<(CardPath, T)>) -> Result<Vec<(CardPath, T)>> {
    let prefix = format!("{}/", folder.folded());
    let has_boot = files.iter().any(|(path, _)| {
        let path = path.folded();
        path.strip_prefix(&prefix)
            .is_some_and(|rest| rest == "boot.dol" || rest == "boot.elf")
    });
    ensure!(has_boot, "{folder} gets no boot.dol or boot.elf");
    Ok(files)
}
