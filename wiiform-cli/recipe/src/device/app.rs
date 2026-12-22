// SPDX-License-Identifier: GPL-3.0-or-later
//! Homebrew Channel apps: the `apps` key. Each app is a folder
//! `apps/<name>/` holding `boot.dol` or `boot.elf`. Its archive is placed in
//! that folder, and its `files` below it.
use parmentier_core::{
    ErrorKind, Result,
    archive::{Listing, Member},
    generator::{Generator, Place},
    plan::{PackagePlan, PlanCx},
    recipe::{
        Packages,
        op::FolderGlob,
        path::{DirPath, TreePath},
    },
    tree::Tree,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

/// The `apps` target key.
#[derive(Clone, Copy, Debug)]
pub struct Apps;

/// An app's keys, besides a package's. The schema names an app's package
/// after this type: `App`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(rename = "App")]
pub struct AppKeys {
    /// The archive's folder that becomes the app's folder, for an archive
    /// holding several apps. Without it, the archive must hold exactly one
    /// folder with boot.dol or boot.elf, and nothing outside it.
    pub folder: Option<FolderGlob>,
}

impl Generator for Apps {
    const KEY: &'static str = "apps";
    type Settings = Packages<AppKeys>;

    fn plan(apps: &Self::Settings, cx: &mut PlanCx<'_>) -> Result<Vec<PackagePlan>> {
        apps.iter()
            .map(|app| {
                let root = DirPath::try_from(format!("/apps/{}/", app.key))
                    .map_err(|error| ErrorKind::Recipe(error.to_string()))?;
                if app.value.keys.folder.is_some() && app.value.main.0.is_none() {
                    return Err(ErrorKind::Recipe(
                        "`folder` chooses a folder of the app's archive: give the archive".into(),
                    )
                    .into());
                }
                let place = AppFolder {
                    root: root.clone(),
                    folder: app.value.keys.folder.clone(),
                };
                cx.package(app, place, &root)
            })
            .collect()
    }
}

/// Places an app's archive in its folder, and checks the folder boots.
#[derive(Debug)]
struct AppFolder {
    root: DirPath,
    folder: Option<FolderGlob>,
}

const BOOT_FILES: [&str; 2] = ["boot.dol", "boot.elf"];

fn is_boot_file(path: &TreePath) -> bool {
    path.name()
        .is_some_and(|name| BOOT_FILES.contains(&name.to_lowercase().as_str()))
}

impl AppFolder {
    /// The archive's folder that becomes the app's.
    fn app(&self, listing: &Listing) -> Result<TreePath, String> {
        let candidates: Vec<TreePath> = match &self.folder {
            Some(glob) => listing
                .all_folders()
                .into_iter()
                .filter(|folder| glob.is_match(folder))
                .collect(),
            None => {
                let mut parents: Vec<TreePath> = listing
                    .files
                    .iter()
                    .filter(|member| is_boot_file(&member.path))
                    .map(|member| member.path.prefix(member.path.names().len() - 1))
                    .collect();
                parents.sort();
                parents.dedup();
                parents
            }
        };
        let shown = |folder: &TreePath| format!("{}/", folder.names().join("/"));
        match (candidates.as_slice(), &self.folder) {
            ([one], _) => Ok(one.clone()),
            ([], None) => Err("the archive holds no boot.dol or boot.elf".into()),
            ([], Some(glob)) => Err(format!(
                "{:?} matches no folder of the archive",
                glob.as_str()
            )),
            (several, _) => {
                let names: Vec<String> = several.iter().map(shown).collect();
                Err(format!(
                    "the archive holds several app folders ({}): choose one with `folder`",
                    names.join(", ")
                ))
            }
        }
    }
}

impl Place for AppFolder {
    fn place(&self, listing: &Listing) -> Result<Listing, String> {
        let app = self.app(listing)?;
        let mut placed = Listing::default();
        for member in &listing.files {
            match member.path.strip(&app) {
                Some(rest) => placed.files.push(Member {
                    path: self.root.join(&rest),
                    ..member.clone()
                }),
                // Chosen with `folder`: the rest of the archive is left out.
                None if self.folder.is_some() => {}
                None => {
                    return Err(format!(
                        "{} is outside the app's folder: choose the folder with `folder`",
                        member.path.names().join("/")
                    ));
                }
            }
        }
        placed.folders = listing
            .folders
            .iter()
            .filter_map(|folder| folder.strip(&app))
            .map(|rest| self.root.join(&rest))
            .collect();
        Ok(placed)
    }

    fn check(&self, tree: &Tree) -> Result<(), String> {
        let boots = BOOT_FILES.iter().any(|name| {
            TreePath::parse(name).is_ok_and(|name| tree.file(&self.root.join(&name)).is_some())
        });
        match boots {
            true => Ok(()),
            false => Err(format!("{} holds no boot.dol or boot.elf", self.root)),
        }
    }

    fn describe(&self) -> serde_json::Value {
        json!({
            "app": self.root.to_string(),
            "folder": self.folder.as_ref().map(|glob| glob.as_str()),
        })
    }
}
