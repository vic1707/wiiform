// SPDX-License-Identifier: GPL-3.0-or-later
//! Assets of tagged GitHub releases, and files of repositories at a commit.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::{self, Write},
    rc::Rc,
};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::Deserialize;
use sha1::{Digest, Sha1};

use crate::wad::{Sha256, fetch};

/// An asset of a tagged GitHub release.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "GithubAsset")]
pub(crate) struct Asset {
    /// Repository as owner/name, such as wiidev/usbloadergx.
    pub repo: String,
    /// Release tag, such as v4.0-r1283.
    pub tag: String,
    /// Asset file name, such as usbloadergx_r1283.zip.
    pub asset: String,
}

/// Where a release asset downloads from, and the SHA-256 GitHub states for it.
pub(crate) struct Release {
    pub url: String,
    /// GitHub records digests for assets uploaded since June 2025.
    pub sha256: Option<Sha256>,
}

#[derive(Deserialize)]
struct ReleaseMetadata {
    assets: Vec<AssetMetadata>,
}

#[derive(Deserialize)]
struct AssetMetadata {
    name: String,
    digest: Option<String>,
}

// Names go into URLs unescaped, so they keep to what release names commonly use.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte))
}

impl Asset {
    pub(crate) fn find(&self) -> Result<Release> {
        find(&self.repo, &self.tag, &[self.asset.as_str()])
    }
}

/// Finds the first of `names` among the assets of `repo`'s release `tag`.
pub(crate) fn find(repo: &str, tag: &str, names: &[&str]) -> Result<Release> {
    let valid_repo = repo
        .split_once('/')
        .is_some_and(|(owner, name)| plain(owner) && plain(name));
    ensure!(valid_repo, "GitHub repository must be owner/name: {repo}");
    ensure!(plain(tag), "unsupported GitHub release tag: {tag}");
    ensure!(
        names.iter().all(|name| plain(name)),
        "unsupported GitHub asset name"
    );

    let metadata_url = format!("https://api.github.com/repos/{repo}/releases/tags/{tag}");
    let metadata = fetch(&metadata_url, 1024 * 1024)
        .with_context(|| format!("cannot fetch the {repo} release {tag}"))?;
    let release: ReleaseMetadata = serde_json::from_slice(&metadata)
        .with_context(|| format!("invalid metadata for the {repo} release {tag}"))?;
    let asset = (names.iter())
        .find_map(|name| release.assets.iter().find(|asset| asset.name == *name))
        .with_context(|| {
            format!(
                "the {repo} release {tag} has no asset {}",
                names.join(" or ")
            )
        })?;
    let sha256 = (asset.digest.as_deref())
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .and_then(|hex| hex.parse().ok());
    Ok(Release {
        url: format!(
            "https://github.com/{repo}/releases/download/{tag}/{}",
            asset.name
        ),
        sha256,
    })
}

/// A file of a GitHub repository at a commit.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "GithubFile")]
pub(crate) struct RepoFile {
    /// Repository as owner/name, such as FIX94/Nintendont.
    pub repo: String,
    /// The commit, as its full 40-digit hash: a branch or tag could move.
    pub commit: Commit,
    /// The file's path in the repository, as the repository lists it, such as
    /// loader/loader.dol: wiiform URL-encodes it.
    pub path: String,
    /// The branch the commit must be on, such as master. Checked with one more
    /// request per commit; the file still comes from the commit.
    pub branch: Option<String>,
}

/// A commit's full hash.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, JsonSchema)]
#[schemars(with = "String", extend("pattern" = "^[0-9a-fA-F]{40}$"))]
pub(crate) struct Commit([u8; 20]);

impl<'de> Deserialize<'de> for Commit {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let mut hash = [0; 20];
        hex::decode_to_slice(&text, &mut hash).map_err(|_| {
            serde::de::Error::custom(format!(
                "a commit is its full 40-digit hash, not {text}: a branch, tag or short hash could move"
            ))
        })?;
        Ok(Self(hash))
    }
}

impl fmt::Display for Commit {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&hex::encode(self.0))
    }
}

/// A file as the commit records it: its git object hash (SHA-1) and size.
#[derive(Clone)]
pub(crate) struct GitBlob {
    sha1: [u8; 20],
    size: u64,
}

/// The files of one commit, by path, as GitHub lists its tree.
type Tree = BTreeMap<String, TreeEntry>;

#[derive(Clone, Deserialize)]
struct TreeEntry {
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(with = "hex")]
    sha: [u8; 20],
    size: Option<u64>,
}

#[derive(Deserialize)]
struct TreeMetadata {
    tree: Vec<TreeListing>,
    truncated: bool,
}

#[derive(Deserialize)]
struct TreeListing {
    path: String,
    #[serde(flatten)]
    entry: TreeEntry,
}

#[derive(Deserialize)]
struct Comparison {
    status: String,
}

thread_local! {
    /// The trees already listed, so a commit's files cost one request.
    static TREES: RefCell<BTreeMap<(String, Commit), Rc<Tree>>> = RefCell::default();
    /// The commits already found on a branch, as (repository, commit, branch).
    static ON_BRANCH: RefCell<BTreeSet<(String, Commit, String)>> = RefCell::default();
}

/// Largest comparison read: one commit is asked for, but changed files are listed too.
const COMPARISON_BYTES: usize = 16 * 1024 * 1024;

/// Whether `name` can be a file, folder or branch name part: git refuses empty
/// parts, `.` and `..` lead elsewhere, and control characters have no place.
fn name_part(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.chars().any(char::is_control)
}

/// `text` for a URL path: '/' kept, and every byte but letters, digits, '-',
/// '.', '_' and '~' percent-encoded.
fn url_path(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Largest tree listing read: GitHub stops listing at 7 MB.
const TREE_BYTES: usize = 8 * 1024 * 1024;

impl RepoFile {
    /// Where the file downloads from.
    pub(crate) fn url(&self) -> Result<String> {
        let valid_repo =
            (self.repo.split_once('/')).is_some_and(|(owner, name)| plain(owner) && plain(name));
        ensure!(
            valid_repo,
            "GitHub repository must be owner/name: {}",
            self.repo
        );
        ensure!(
            self.path.split('/').all(name_part),
            "a repository path is folder and file names joined by '/': {}",
            self.path
        );
        if let Some(branch) = &self.branch {
            ensure!(
                branch.split('/').all(name_part) && !branch.contains(char::is_whitespace),
                "unsupported branch name: {branch}"
            );
        }
        Ok(format!(
            "https://raw.githubusercontent.com/{}/{}/{}",
            self.repo,
            self.commit,
            url_path(&self.path)
        ))
    }

    /// The file as the commit records it, from GitHub's listing of the commit's tree.
    pub(crate) fn find(&self) -> Result<GitBlob> {
        self.url()?;
        let tree = self.tree()?;
        let entry = (tree.get(&self.path)).with_context(|| {
            let hint = if self.path.contains('%') {
                ": give the path as the repository lists it, not URL-encoded"
            } else {
                ""
            };
            format!(
                "the {} commit {} has no file {}{hint}",
                self.repo, self.commit, self.path
            )
        })?;
        let what = match (entry.kind.as_str(), entry.mode.as_str()) {
            ("blob", "100644" | "100755") => None,
            ("blob", "120000") => Some("a symbolic link"),
            ("tree", _) => Some("a folder"),
            ("commit", _) => Some("a submodule"),
            _ => Some("not a regular file"),
        };
        if let Some(what) = what {
            bail!(
                "{} in the {} commit {} is {what}",
                self.path,
                self.repo,
                self.commit
            );
        }
        if let Some(branch) = &self.branch {
            self.check_branch(branch)?;
        }
        Ok(GitBlob {
            sha1: entry.sha,
            size: entry.size.context("GitHub lists no size for the file")?,
        })
    }

    /// Refuses a commit that is not on `branch`, as GitHub compares them.
    fn check_branch(&self, branch: &str) -> Result<()> {
        let key = (self.repo.clone(), self.commit, branch.to_owned());
        if ON_BRANCH.with_borrow(|known| known.contains(&key)) {
            return Ok(());
        }
        let (repo, commit) = (&self.repo, self.commit);
        let url = format!(
            "https://api.github.com/repos/{repo}/compare/{}...{commit}?per_page=1",
            url_path(branch)
        );
        let comparison = fetch(&url, COMPARISON_BYTES)
            .with_context(|| format!("cannot compare the {repo} branch {branch} with {commit}"))?;
        let comparison: Comparison = serde_json::from_slice(&comparison)
            .with_context(|| format!("invalid comparison of the {repo} branch {branch}"))?;
        // The commit is on the branch when the branch is it or has moved past it.
        ensure!(
            matches!(comparison.status.as_str(), "identical" | "behind"),
            "the {repo} commit {commit} is not on the branch {branch}"
        );
        ON_BRANCH.with_borrow_mut(|known| known.insert(key));
        Ok(())
    }

    fn tree(&self) -> Result<Rc<Tree>> {
        let key = (self.repo.clone(), self.commit);
        if let Some(tree) = TREES.with_borrow(|trees| trees.get(&key).cloned()) {
            return Ok(tree);
        }
        let (repo, commit) = (&self.repo, self.commit);
        let url = format!("https://api.github.com/repos/{repo}/git/trees/{commit}?recursive=1");
        let listing = fetch(&url, TREE_BYTES)
            .with_context(|| format!("cannot list the files of the {repo} commit {commit}"))?;
        let listing: TreeMetadata = serde_json::from_slice(&listing)
            .with_context(|| format!("invalid file list for the {repo} commit {commit}"))?;
        ensure!(
            !listing.truncated,
            "GitHub lists the {repo} commit {commit} only in part: the repository is too large"
        );
        let tree = Rc::new(
            (listing.tree.into_iter())
                .map(|item| (item.path, item.entry))
                .collect::<Tree>(),
        );
        TREES.with_borrow_mut(|trees| trees.insert(key, Rc::clone(&tree)));
        Ok(tree)
    }
}

/// A writer that checks what passes through against a file the commit records.
pub(crate) struct BlobCheck<W> {
    inner: W,
    expected: GitBlob,
    digest: Sha1,
    written: u64,
}

impl<W: Write> BlobCheck<W> {
    pub(crate) fn new(inner: W, expected: GitBlob) -> Self {
        // Git hashes a file with a header giving its type and size.
        let mut digest = Sha1::new();
        digest.update(format!("blob {}\0", expected.size).as_bytes());
        Self {
            inner,
            expected,
            digest,
            written: 0,
        }
    }

    /// The inner writer, once everything written is the commit's file.
    pub(crate) fn finish(self) -> Result<W> {
        let sha1: [u8; 20] = self.digest.finalize().into();
        ensure!(
            self.written == self.expected.size && sha1 == self.expected.sha1,
            "the download does not match the file the commit records"
        );
        Ok(self.inner)
    }
}

impl<W: Write> Write for BlobCheck<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.digest.update(&buffer[..written]);
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
