// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs;

use base64::{Engine, engine::general_purpose::STANDARD};

use super::*;
use crate::{
    nand::{
        menu::Menu,
        priiloader::{Autoboot, BackgroundMusic, DiscIos, Hack, ReturnTo, UsbGecko},
        setup::{Display, Language, SensorBar, display::Aspect},
        titles::cios::{Kind as CiosKind, d2x::Module},
    },
    wad::tests::with_fetch,
};

const WAD: [u8; 0x40] = [7; 0x40];

/// `yaml` as the `nand` key of a recipe.
fn nested(yaml: &str) -> String {
    let indented: String = yaml.lines().map(|line| format!("  {line}\n")).collect();
    format!("nand:\n{indented}")
}

/// Reads `yaml` as the `nand` part of a recipe.
fn read(yaml: &str) -> Result<Nand> {
    read_recipe(&nested(yaml)).map(|recipe| recipe.nand)
}

fn read_recipe(yaml: &str) -> Result<Recipe> {
    read_recipe_with(yaml, Collisions::default())
}

fn read_recipe_with(yaml: &str, collisions: Collisions) -> Result<Recipe> {
    Recipe::read(yaml.as_bytes(), Path::new("."), &store(), collisions)
}

/// Where the tests' downloads are kept: one directory per test process.
fn store() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("wiiform-recipe-tests-{}", std::process::id()))
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::of(bytes).0)
}

/// The keys of a WAD entry carrying `WAD` inline.
fn inline() -> String {
    format!("inline: {}, sha256: {}", STANDARD.encode(WAD), sha(&WAD))
}

fn message<T: std::fmt::Debug>(result: Result<T>) -> String {
    format!("{:#}", result.expect_err("the recipe must be rejected"))
}

#[test]
fn hbc_reborn_uses_the_release_digest_or_a_supplied_hash() -> Result<()> {
    let digest = sha(&WAD);
    for (version, name, sha256, asset_digest) in [
        (
            "2.3.4",
            "hbc-reborn-2.3.4-OHBC.wad",
            String::new(),
            format!("\"sha256:{digest}\""),
        ),
        (
            "1.12.1",
            "hbc-1.12.1-OHBC.wad",
            format!(", sha256: {digest}"),
            "null".to_owned(),
        ),
    ] {
        let yaml = format!("menu: 4.3E\nhbc: {{reborn: {{version: {version}{sha256}}}}}");
        let recipe = with_fetch(
            move |url, _| {
                if url.starts_with("https://api.github.com/") {
                    assert!(url.ends_with(&format!("/releases/tags/v{version}")));
                    Ok(format!(
                        r#"{{"assets":[{{"name":"other.wad"}},{{"name":"{name}","digest":{asset_digest}}}]}}"#
                    ).into_bytes())
                } else {
                    assert!(url.ends_with(&format!("/v{version}/{name}")));
                    Ok(WAD.to_vec())
                }
            },
            || read(&yaml),
        )?;
        assert_eq!(&*recipe.hbc.unwrap().0, WAD);
    }
    for metadata in [
        r#"{"assets":[{"name":"hbc-reborn-2.3.4-LULZ.wad"}]}"#,
        r#"{"assets":[{"name":"hbc-reborn-2.3.4-OHBC.wad"}]}"#,
        r#"{"assets":[{"name":"hbc-reborn-2.3.4-OHBC.wad","digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}]}"#,
    ] {
        let result = with_fetch(
            move |url, _| {
                if url.starts_with("https://api.github.com/") {
                    Ok(metadata.as_bytes().to_vec())
                } else {
                    Ok(WAD.to_vec())
                }
            },
            || read("menu: 4.3E\nhbc: {reborn: {version: 2.3.4}}"),
        );
        assert!(result.is_err(), "{metadata}");
    }
    Ok(())
}

#[test]
fn hbc_takes_exactly_one_variant() -> Result<()> {
    let wad = inline();
    let recipe = read(&format!("menu: 4.3E\nhbc: {{custom: {{{wad}}}}}"))?;
    assert_eq!(&*recipe.hbc.unwrap().0, WAD);
    for fields in [
        "reborn: {version: '1.2'}".to_owned(),
        "classic: {}".to_owned(),
        "custom: {path: file.wad}".to_owned(),
        format!("custom: {{version: 1.16.0, {wad}}}"),
        format!("reborn: {{version: 1.16.0}}, custom: {{{wad}}}"),
    ] {
        assert!(
            read(&format!("menu: 4.3E\nhbc: {{{fields}}}")).is_err(),
            "{fields}"
        );
    }
    Ok(())
}

#[test]
fn a_wad_is_one_source_whose_bytes_match_its_hash() -> Result<()> {
    let title = |fields: &str| {
        read(&format!(
            "menu: 4.3E\ntitles:\n  channels:\n    - {fields}\n"
        ))
    };
    let encoded = STANDARD.encode(WAD);
    let digest = sha(&WAD);
    let (first, second) = encoded.split_at(40);
    let block = format!("sha256: {digest}\n      inline: |\n        {first}\n        {second}");
    assert_eq!(&*title(&block)?.titles.channels[0].wad, WAD);

    // The recipe holds inline bytes itself, so their SHA-256 is optional.
    assert_eq!(
        &*title(&format!("inline: {encoded}"))?.titles.channels[0].wad,
        WAD
    );
    // A URL needs one, and is refused before anything is downloaded.
    assert!(message(title("url: https://example.com/a.wad")).contains("required for a url"));

    let wrong = sha(b"something else");
    let small = STANDARD.encode([7; 0x3f]);
    assert!(
        message(title(&format!("inline: {encoded}\n      sha256: {wrong}"))).contains("SHA-256")
    );
    assert!(
        message(title(&format!(
            "inline: {small}\n      sha256: {}",
            sha(&[7; 0x3f])
        )))
        .contains("size")
    );
    for bad in [
        format!("inline: {encoded}\n      path: a.wad\n      sha256: {digest}"),
        format!("inline: {encoded}\n      url: https://example.com/a.wad\n      sha256: {digest}"),
        format!("sha256: {digest}"),
        format!("inline: '***'\n      sha256: {digest}"),
        format!("inline: !!binary {encoded}\n      sha256: {digest}"),
        format!("path: null\n      sha256: {digest}"),
        format!("inline: {encoded}\n      sha256: {digest}\n    unexpected: true"),
    ] {
        assert!(title(&bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn a_url_source_is_fetched_within_the_wad_size_limit() -> Result<()> {
    const URL: &str = "https://example.com/package.wad";
    let yaml = format!(
        "menu: 4.3E\ntitles: {{channels: [{{url: {URL}, sha256: {}}}]}}",
        sha(&WAD)
    );
    let recipe = with_fetch(
        |requested, limit| {
            assert_eq!(requested, URL);
            assert_eq!(limit, 0x2100_0000);
            Ok(WAD.to_vec())
        },
        || read(&yaml),
    )?;
    assert_eq!(&*recipe.titles.channels[0].wad, WAD);
    assert!(with_fetch(|_, _| Ok(vec![]), || read(&yaml)).is_err());
    assert!(with_fetch(|_, _| anyhow::bail!("offline"), || read(&yaml)).is_err());
    Ok(())
}

#[test]
fn titles_and_cios_accept_only_their_own_fields() -> Result<()> {
    let target = "target: {slot: 249, base: 56, revision: 65535}";
    let wad = inline();
    let titles = |fields: &str| read(&format!("menu: 4.3E\ntitles: {{channels: [{{{fields}}}]}}"));
    let cios = |fields: &str| read(&format!("menu: 4.3E\ntitles: {{cios: [{{{fields}}}]}}"));

    assert!(!titles(&wad)?.titles.channels[0].allow_unsigned);
    assert!(
        titles(&format!("{wad}, allow_unsigned: true"))?
            .titles
            .channels[0]
            .allow_unsigned
    );
    let recipe = cios(&format!("{wad}, {target}"))?;
    let cios_entry = &recipe.titles.cios[0];
    assert_eq!(
        Some(cios_entry.target.title_id()),
        TitleId::new(0x0000_0001_0000_00f9)
    );
    assert!(matches!(&cios_entry.kind, CiosKind::Prebuilt(wad) if **wad == WAD));

    for fields in [
        format!("{wad}, unexpected: true"),
        format!("{wad}, {target}"),
        format!("{wad}, allow_unsigned: false, allow_unsigned: true"),
        format!("source: {{{wad}}}"),
    ] {
        assert!(titles(&fields).is_err(), "{fields}");
    }
    for fields in [
        target.to_owned(),
        wad.clone(),
        format!("{wad}, {target}, allow_unsigned: true"),
    ] {
        assert!(cios(&fields).is_err(), "{fields}");
    }
    Ok(())
}

#[test]
fn a_path_is_relative_to_the_recipe_and_names_a_regular_file() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("wiiform-path-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    fs::write(dir.join("payload.wad"), WAD)?;
    std::os::unix::fs::symlink("payload.wad", dir.join("linked.wad"))?;
    let digest = sha(&WAD);
    let title = |path: &str| {
        format!("menu: 4.3E\ntitles: {{channels: [{{path: {path}, sha256: {digest}}}]}}")
    };

    let recipe = Recipe::read(
        nested(&title("linked.wad")).as_bytes(),
        &dir,
        &store(),
        Collisions::default(),
    )?
    .nand;
    assert_eq!(&*recipe.titles.channels[0].wad, WAD);
    for bad in [".", "missing.wad"] {
        assert!(
            Recipe::read(
                nested(&title(bad)).as_bytes(),
                &dir,
                &store(),
                Collisions::default(),
            )
            .is_err(),
            "{bad}"
        );
    }
    assert!(read(&title("linked.wad")).is_err(), "another directory");
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn a_local_path_needs_no_sha256_but_is_checked_against_one() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("wiiform-local-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    fs::write(dir.join("payload.wad"), WAD)?;
    fs::write(dir.join("gc.cfg"), b"config")?;
    let read = |nand: &str, sd: &str| {
        Recipe::read(
            format!("nand: {{menu: 4.3E{nand}}}\nsd: {sd}").as_bytes(),
            &dir,
            &store(),
            Collisions::default(),
        )
    };
    let channel = |hash: &str| format!(", titles: {{channels: [{{path: payload.wad{hash}}}]}}");
    let bundle = |hash: &str| {
        format!("{{bundles: [{{path: ./gc.cfg{hash}, to: /rvloader/defaults/gc.cfg}}]}}")
    };

    let recipe = read(&channel(""), &bundle(""))?;
    assert_eq!(&*recipe.nand.titles.channels[0].wad, WAD);
    let files: Vec<(String, Vec<u8>)> = (recipe.sd.iter().flat_map(|sd| sd.files()))
        .map(|(path, blob)| Ok((path.to_string(), blob.bytes()?)))
        .collect::<Result<_>>()?;
    assert_eq!(
        files,
        [("/rvloader/defaults/gc.cfg".to_owned(), b"config".to_vec())]
    );

    let wrong = format!(", sha256: {}", sha(b"other"));
    assert!(message(read(&channel(&wrong), "{}")).contains("does not match its SHA-256"));
    assert!(message(read("", &bundle(&wrong))).contains("does not match its SHA-256"));
    read(
        &channel(&format!(", sha256: {}", sha(&WAD))),
        &bundle(&format!(", sha256: {}", sha(b"config"))),
    )?;
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn removals_and_setup_follow_the_menu_after_an_override() -> Result<()> {
    let mut recipe = read("menu: 4.3E\nremove: [news-channel, forecast-channel, news-channel]")?;
    let ids = |recipe: &Nand| -> Vec<u64> {
        (recipe.remove.iter())
            .flat_map(|channel| channel.title_ids(recipe.menu))
            .map(TitleId::as_u64)
            .collect()
    };
    assert_eq!(
        ids(&recipe),
        [
            0x0001_0002_4841_4650,
            0x0001_0002_4841_4641,
            0x0001_0002_4841_4750,
            0x0001_0002_4841_4741
        ]
    );
    recipe.menu = Menu::J43;
    recipe.validate()?;
    assert_eq!(ids(&recipe)[0], 0x0001_0002_4841_464a);

    let mut recipe = read("menu: 4.3E\nsetup: {language: de, country: FR}")?;
    recipe.menu = Menu::U43;
    assert!(recipe.validate().is_err());
    for yaml in [
        "menu: 4.3E\nsetup: {language: en, country: '110'}",
        "menu: 4.3E\nsetup: {language: ja, country: GB}",
        "menu: 4.3J\nsetup: {language: ja, country: GB}",
        "menu: 4.3E\nremove: [disc-channel]",
        "menu: 4.3E\nremove: ['0001000248414650']",
    ] {
        assert!(read(yaml).is_err(), "{yaml}");
    }
    Ok(())
}

#[test]
fn display_is_part_of_first_run_setup() -> Result<()> {
    for yaml in ["menu: 4.3E", "menu: 4.3E\nsetup: null"] {
        assert!(read(yaml)?.setup.is_none());
    }
    // The locale has no default: wiiform would have to guess it from the menu.
    for yaml in ["{}", "{language: fr}", "{country: FR}"] {
        let result = read(&format!("menu: 4.3E\nsetup: {yaml}"));
        assert!(message(result).contains("missing field"), "{yaml}");
    }
    let setup = read("menu: 4.3E\nsetup: {language: fr, country: FR}")?.setup;
    let setup = setup.context("expected setup settings")?;
    assert_eq!(
        (setup.language, setup.country.as_alpha2()),
        (Language::Fr, "FR")
    );
    assert_eq!(setup.nickname.as_ref(), "Wii");
    assert_eq!(setup.sensor_bar, SensorBar::Above);
    assert_eq!(setup.display, Display::default());

    let recipe = read(
        "menu: 4.3E\nsetup: {language: en, country: GB, nickname: 'Éééééééééé', display: {aspect: '16:9', progressive: true}}",
    )?;
    let setup = recipe.setup.context("expected setup settings")?;
    assert_eq!(setup.nickname.as_ref(), "Éééééééééé");
    assert_eq!(setup.display.aspect, Aspect::SixteenNine);
    assert!(setup.display.progressive);
    assert!(!setup.display.pal60);
    assert!(read("menu: 4.3E\ndisplay: {}").is_err());
    Ok(())
}

#[test]
fn priiloader_takes_settings_and_a_list_of_hacks() -> Result<()> {
    let recipe = read(
        "menu: 4.3E\npriiloader: {stop_disc: true, autoboot: homebrew_channel, hacks: [wiimmfi, fix_480p]}",
    )?;
    let config = recipe.priiloader.context("expected Priiloader settings")?;
    assert!(config.stop_disc && !config.white_background);
    assert_eq!(config.autoboot, Some(Autoboot::HomebrewChannel));
    assert_eq!(config.hacks, [Hack::Wiimmfi, Hack::Fix480p]);

    let recipe = read("menu: 4.3E\npriiloader: {}")?;
    assert_eq!(recipe.priiloader, Some(Priiloader::default()));
    assert_eq!(Autoboot::default(), Autoboot::SystemMenu);
    assert!(read("menu: 4.3E\npriiloader: null")?.priiloader.is_none());
    for priiloader in [
        "{app: override.app}",
        "{hacks: [unknown]}",
        "{hacks: {fix_480p: true}}",
    ] {
        assert!(
            read(&format!("menu: 4.3E\npriiloader: {priiloader}")).is_err(),
            "{priiloader}"
        );
    }
    Ok(())
}

/// An RVLoader release whose installer carries `bootloaders`, and whose Wi-Fi
/// driver is `wifi_module`, under the release's versioned top folder.
fn rvloader_release(bootloaders: &[&[u8]], wifi_module: &[u8]) -> Vec<u8> {
    let mut installer = crate::nand::rvloader::sample_dol(&[0; 64]);
    for bootloader in bootloaders {
        installer.extend_from_slice(bootloader);
    }
    // Priiloader's app, which the installer carries too.
    installer.extend(crate::nand::rvloader::sample_dol(b"Priiloader"));
    installer.extend_from_slice(wifi_module);
    zip_of(
        &[
            ("RVLoader_v2.1/apps/RVLoader/installer.dol", &installer),
            ("RVLoader_v2.1/rvloader/Hiidra/modules/wd.bin", wifi_module),
            ("RVLoader_v2.1/apps/RVLoader/boot.dol", b"RVLoader itself"),
        ],
        &[],
    )
}

#[test]
fn priiloader_boots_the_file_the_recipe_gives() -> Result<()> {
    let dol = crate::nand::rvloader::sample_dol(b"USB Loader GX");
    let file = |dol: &[u8]| format!("{{dol: {{{}}}, hardware_access: true}}", inline_file(dol));
    let priiloader = |settings: &str| read(&format!("menu: 4.3E\npriiloader: {{{settings}}}"));

    let recipe = priiloader(&format!(
        "autoboot: file, return_to: autoboot, file: {}",
        file(&dol)
    ))?;
    let config = recipe.priiloader.context("expected Priiloader")?;
    let boot_file = config.file.context("expected a boot file")?;
    assert_eq!(
        (&boot_file.dol[..], boot_file.hardware_access),
        (&dol[..], true)
    );
    assert_eq!(config.autoboot, Some(Autoboot::File));
    // Priiloader's menu starts the file too, so it needs no file destination.
    assert!(
        priiloader(&format!("file: {}", file(&dol)))?
            .priiloader
            .is_some()
    );

    for settings in ["autoboot: file", "return_to: file"] {
        let result = priiloader(settings);
        assert!(
            message(result).contains("requires priiloader.file"),
            "{settings}"
        );
    }
    let mut outside = dol.clone();
    outside.truncate(0x100 + 4);
    for (bad, error) in [
        (&b"not a dol"[..], "at most 32 MiB"),
        (&vec![0; 0x200][..], "loads nothing"),
        (&outside[..], "lies outside it"),
    ] {
        let result = priiloader(&format!("file: {}", file(bad)));
        assert!(message(result).contains(error), "{error}");
    }
    assert!(
        message(priiloader(
            "file: {dol: {path: x}, hardware_access: true, extra: 1}"
        ))
        .contains("unknown field")
    );
    Ok(())
}

#[test]
fn a_pinned_file_can_be_one_member_of_an_archive() -> Result<()> {
    let dol = crate::nand::rvloader::sample_dol(b"UNEO booter");
    let zip = zip_of(
        &[("uneoboot.dol", &dol), ("source/main.cpp", b"int main;")],
        &[],
    );
    let priiloader = |dol: &str| {
        read(&format!(
            "menu: 4.3E\npriiloader: {{file: {{dol: {dol}, hardware_access: false}}}}"
        ))
    };
    // sha256 is the archive's: the member is as trusted as the archive.
    let member = |path: &str| format!("{{{}, member: {path}}}", inline_file(&zip));
    let recipe = priiloader(&member("uneoboot.dol"))?;
    let file = recipe.priiloader.and_then(|config| config.file);
    assert_eq!(file.context("expected a boot file")?.dol, dol);

    for (path, error) in [
        ("main.cpp", "holds no file main.cpp"),
        ("/uneoboot.dol", "holds no file /uneoboot.dol"),
        // zip_of adds the folder apps/: a folder is no file.
        ("apps/", "holds no file apps/"),
    ] {
        assert!(message(priiloader(&member(path))).contains(error), "{path}");
    }
    let wrong = format!(
        "{{inline: {}, sha256: {}, member: uneoboot.dol}}",
        STANDARD.encode(&zip),
        sha(&dol)
    );
    assert!(message(priiloader(&wrong)).contains("does not match its SHA-256"));
    let not_archive = format!("{{{}, member: uneoboot.dol}}", inline_file(&dol));
    assert!(message(priiloader(&not_archive)).contains("expected a zip or RAR archive"));
    Ok(())
}

#[test]
fn rvloader_requires_priiloader_and_owns_its_boot_settings() -> Result<()> {
    let dol = crate::nand::rvloader::sample_dol(b"RVLoader bootloader 00");
    const WD: [u8; 4] = [4, 5, 6, 7];
    let release = rvloader_release(&[&dol], &WD);
    let rvloader = |sha256: &str, options: &str| {
        format!(
            "rvloader: {{release: {{inline: {}, sha256: {sha256}}}, {options}}}",
            STANDARD.encode(&release)
        )
    };
    let read = |yaml: String| read(&format!("menu: 4.3E\n{yaml}"));
    let options = "patch_out_wifi: true, vga: false";
    let good = rvloader(&sha(&release), options);

    let recipe = read(format!("{good}\npriiloader: {{stop_disc: true}}"))?;
    let loaded = recipe.rvloader.as_ref().context("expected RVLoader")?;
    assert_eq!(
        (&*loaded.bootloader, &*loaded.wifi_module),
        (&dol[..], &WD[..])
    );
    let ios = loaded.ios();
    assert_eq!(ios.map(|ios| ios.slot), [236, 240, 241, 36, 58, 80]);
    assert!(ios.iter().all(|ios| ios.without_wifi));
    assert_eq!(
        ios.map(|ios| ios.es_patches),
        [true, false, false, false, false, false]
    );
    let config = recipe
        .priiloader
        .context("expected Priiloader")?
        .booting_file();
    assert_eq!(config.autoboot, Some(Autoboot::File));
    assert_eq!(config.return_to, Some(ReturnTo::Autoboot));
    assert!(config.stop_disc);

    let keep_wifi = read(format!(
        "{}\npriiloader: {{}}",
        rvloader(&sha(&release), "patch_out_wifi: false, vga: false")
    ))?;
    let ios = keep_wifi.rvloader.context("expected RVLoader")?.ios();
    assert_eq!(
        ios.map(|ios| ios.without_wifi),
        [true, true, true, false, false, false]
    );

    assert!(message(read(good.clone())).contains("requires a priiloader section"));
    for setting in [
        "autoboot: file",
        "autoboot: system_menu",
        "return_to: autoboot",
    ] {
        let result = read(format!("{good}\npriiloader: {{{setting}}}"));
        assert!(message(result).contains("remove them"), "{setting}");
    }
    let file = format!("{{dol: {{{}}}, hardware_access: false}}", inline_file(&dol));
    let result = read(format!("{good}\npriiloader: {{file: {file}}}"));
    assert!(message(result).contains("remove file from priiloader"));
    let vga = rvloader(&sha(&release), "patch_out_wifi: true, vga: true");
    for (setup, error) in [
        ("", "requires setup.display.progressive"),
        (
            "setup: {language: en, country: GB, display: {pal60: true}}",
            "requires setup.display.progressive",
        ),
        (
            "setup: {language: en, country: GB, display: {progressive: true}}",
            "requires setup.display.pal60",
        ),
    ] {
        let result = read(format!("{vga}\npriiloader: {{}}\n{setup}"));
        assert!(message(result).contains(error), "{setup}");
    }
    read(format!(
        "{vga}\npriiloader: {{}}\nsetup: {{language: en, country: GB, display: {{progressive: true, pal60: true}}}}"
    ))?;

    let wrong = rvloader(&sha(&WAD), options);
    assert!(message(read(wrong)).contains("does not match its SHA-256"));
    for missing in ["patch_out_wifi: true", "vga: false"] {
        assert!(
            read(rvloader(&sha(&release), missing)).is_err(),
            "{missing}"
        );
    }
    Ok(())
}

#[test]
fn rvloader_takes_its_files_from_the_release() -> Result<()> {
    let bootloader = crate::nand::rvloader::sample_dol(b"RVLoader bootloader 00");
    let other = crate::nand::rvloader::sample_dol(b"RVLoader bootloader 01");
    let from = |release: &[u8]| Rvloader::from_release(release, false, false);
    let installer = |parts: &[&[u8]]| {
        let mut installer = crate::nand::rvloader::sample_dol(&[0; 64]);
        installer.extend(parts.concat());
        installer
    };
    let loaded = from(&rvloader_release(&[&bootloader], b"driver"))?;
    assert_eq!(&*loaded.bootloader, &bootloader[..]);
    assert_eq!(&*loaded.wifi_module, b"driver");
    // A release laid out without a top folder works too.
    let flat = zip_of(
        &[
            (
                "apps/RVLoader/installer.dol",
                &installer(&[&bootloader, b"driver"]),
            ),
            ("rvloader/Hiidra/modules/wd.bin", b"driver"),
        ],
        &[],
    );
    assert_eq!(&*from(&flat)?.bootloader, &bootloader[..]);

    for (release, error) in [
        (rvloader_release(&[], b"driver"), "carries 0 DOLs"),
        (
            rvloader_release(&[&bootloader, &other], b"driver"),
            "carries 2 DOLs",
        ),
        (
            zip_of(&[("apps/RVLoader/boot.dol", b"x")], &[]),
            "holds no apps/RVLoader/installer.dol",
        ),
        (
            zip_of(
                &[("apps/RVLoader/installer.dol", &installer(&[&bootloader]))],
                &[],
            ),
            "holds no rvloader/Hiidra/modules/wd.bin",
        ),
        (
            zip_of(
                &[
                    (
                        "apps/RVLoader/installer.dol",
                        &installer(&[&bootloader, b"driver"]),
                    ),
                    (
                        "rvloader/Hiidra/modules/wd.bin",
                        b"a driver the installer lacks",
                    ),
                ],
                &[],
            ),
            "is not the Wi-Fi driver",
        ),
    ] {
        assert!(message(from(&release)).contains(error), "{error}");
    }
    Ok(())
}

/// The keys `yaml`, as the `nand` part of a recipe, leaves to Wiiform.
fn defaulted(yaml: &str) -> Result<Vec<String>> {
    let recipe = read_recipe(&nested(yaml))?;
    Ok((recipe.defaulted.iter())
        .map(|defaulted| format!("{}={}", defaulted.key, defaulted.value))
        .collect())
}

#[test]
fn the_build_is_told_each_value_the_recipe_leaves_out() -> Result<()> {
    let all = [
        "nand.priiloader.autoboot=system_menu",
        "nand.priiloader.dump_gecko_text=false",
        "nand.priiloader.ignore_shutdown_mode=false",
        "nand.priiloader.lid_slot_on_error=false",
        "nand.priiloader.preferred_mount_point=auto",
        "nand.priiloader.return_to=system_menu",
        "nand.priiloader.show_rc_updates=false",
        "nand.priiloader.shutdown_to=none",
        "nand.priiloader.stop_disc=false",
        "nand.priiloader.white_background=false",
        "nand.setup.display.aspect=4:3",
        "nand.setup.display.pal60=false",
        "nand.setup.display.progressive=false",
        "nand.setup.nickname=Wii",
        "nand.setup.sensor_bar=above",
    ];
    let bare = "menu: 4.3E\nsetup: {language: en, country: GB}\npriiloader: {}";
    assert_eq!(defaulted(bare)?, all);

    // Sections left out, empty lists and safety switches are not defaults.
    assert!(defaulted("menu: 4.3E")?.is_empty());
    let channel = format!("menu: 4.3E\ntitles: {{channels: [{{{}}}]}}", inline());
    assert!(defaulted(&channel)?.is_empty());

    let partial = "menu: 4.3E\nsetup: {language: en, country: GB, nickname: Speed, display: {aspect: '16:9'}}";
    assert_eq!(
        defaulted(partial)?,
        [
            "nand.setup.display.pal60=false",
            "nand.setup.display.progressive=false",
            "nand.setup.sensor_bar=above",
        ]
    );
    let given = "menu: 4.3E
setup: {language: en, country: GB, nickname: Wii, sensor_bar: above,
  display: {aspect: '4:3', progressive: false, pal60: false}}
priiloader: {autoboot: system_menu, return_to: system_menu, shutdown_to: none,
  preferred_mount_point: auto, stop_disc: false, lid_slot_on_error: false,
  ignore_shutdown_mode: false, white_background: false, dump_gecko_text: false,
  show_rc_updates: false}";
    assert!(defaulted(given)?.is_empty(), "stated, even as the default");

    // Every key of these mappings that may be left out is reported.
    let schema: serde_json::Value = serde_json::from_str(&crate::json_schema()?)?;
    for (name, path) in [
        ("Setup", "nand.setup"),
        ("Display", "nand.setup.display"),
        ("Priiloader", "nand.priiloader"),
    ] {
        let definition = &schema["$defs"][name];
        let properties = definition["properties"]
            .as_object()
            .context("expected keys")?;
        let required = definition["required"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for key in properties.keys() {
            let reported = all.iter().any(|entry| {
                entry.starts_with(&format!("{path}.{key}="))
                    || entry.starts_with(&format!("{path}.{key}."))
            });
            let optional = !required.contains(&key.as_str().into());
            assert!(
                reported
                    || !optional
                    || matches!(
                        key.as_str(),
                        "hacks" | "background_music" | "usb_gecko" | "force_disc_ios" | "file"
                    ),
                "{path}.{key} may be left out but is not reported"
            );
        }
    }
    Ok(())
}

#[test]
fn rvloader_sets_priiloader_autoboot_and_return_to_rather_than_defaults() -> Result<()> {
    let release = rvloader_release(
        &[&crate::nand::rvloader::sample_dol(
            b"RVLoader bootloader 00",
        )],
        b"driver",
    );
    let yaml = format!(
        "menu: 4.3E\npriiloader: {{}}\nrvloader: {{release: {{inline: {}}}, patch_out_wifi: false, vga: false}}",
        STANDARD.encode(&release)
    );
    let defaulted = defaulted(&yaml)?;
    assert!(!defaulted.is_empty());
    assert!(
        (defaulted.iter())
            .all(|entry| !entry.contains(".autoboot=") && !entry.contains(".return_to=")),
        "{defaulted:?}"
    );
    Ok(())
}

#[test]
fn the_schema_requires_sha256_beside_a_url_only() -> Result<()> {
    let schema: serde_json::Value = serde_json::from_str(&crate::json_schema()?)?;
    let validator = jsonschema::validator_for(&schema)?;
    let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let github = "github: {repo: owner/app, tag: v1, asset: app.zip}";
    let target = "target: {slot: 249, base: 56, revision: 65535}";
    let recipe = |yaml: String| -> Result<serde_json::Value> {
        Ok(serde_saphyr::from_str(&format!(
            "nand: {{menu: 4.3E}}\n{yaml}"
        ))?)
    };
    let entries = |source: &str| {
        [
            format!("sd: {{bundles: [{{{source}, to: /x}}]}}"),
            format!("sd: {{apps: {{x: {{{source}}}}}}}"),
            format!("sd: {{apps: {{x: {{files: {{boot.dol: {{{source}}}}}}}}}}}"),
        ]
    };
    let nand = |source: &str| {
        [
            format!("{{channels: [{{{source}}}]}}"),
            format!("{{cios: [{{{source}, {target}}}]}}"),
            format!("{{cios: [{{d2x: {{{source}}}, {target}}}]}}"),
        ]
        .map(|titles| format!("nand: {{menu: 4.3E, titles: {titles}}}"))
        .into_iter()
        .chain([format!(
            "nand: {{menu: 4.3E, priiloader: {{}}, rvloader: {{release: {{{source}}}, patch_out_wifi: false, vga: false}}}}"
        )])
    };
    let all = |source: &str| -> Result<Vec<serde_json::Value>> {
        let nand = nand(source).map(|yaml| serde_saphyr::from_str(&yaml));
        let mut values: Vec<serde_json::Value> = nand.into_iter().collect::<Result<_, _>>()?;
        for yaml in entries(source) {
            values.push(recipe(yaml)?);
        }
        Ok(values)
    };
    for source in [
        "path: x.zip".to_owned(),
        "inline: AAAA".to_owned(),
        github.to_owned(),
        format!("url: 'https://example.com/x.zip', sha256: {hash}"),
        format!("path: x.zip, sha256: {hash}"),
    ] {
        for value in all(&source)? {
            let errors: Vec<String> = validator
                .iter_errors(&value)
                .map(|e| e.to_string())
                .collect();
            assert!(errors.is_empty(), "{source} in {value}: {errors:?}");
        }
    }
    for value in all("url: 'https://example.com/x.zip'")? {
        assert!(
            !validator.is_valid(&value),
            "a url without sha256 in {value}"
        );
    }
    Ok(())
}

#[test]
fn the_documented_example_is_a_valid_recipe() -> Result<()> {
    // The example names a WAD that does not exist; give it one.
    let example = include_str!("../../../docs/recipe.example.yaml");
    let placeholder = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let example = example
        .replacen(
            "path: wads/example-pal-channel.wad",
            &format!("inline: {}", STANDARD.encode(WAD)),
            1,
        )
        .replacen(placeholder, &sha(&WAD), 1);
    let app = zip_of(&[("apps/Example/boot.dol", b"dol")], &[]);
    let example = example.replacen(
        &format!("path: sd/example-app.zip\n      sha256: \"{placeholder}\""),
        &format!(
            "inline: {}\n      sha256: {}",
            STANDARD.encode(&app),
            sha(&app)
        ),
        1,
    );
    let recipe = read_recipe(&example)?;
    assert_eq!(recipe.sd.as_ref().context("expected sd")?.files().len(), 1);
    let recipe = recipe.nand;
    assert_eq!(recipe.remove.len(), 2);
    assert_eq!(&*recipe.titles.channels[0].wad, WAD);
    assert_eq!(recipe.priiloader.unwrap().hacks, [Hack::Fix480p]);
    Ok(())
}

#[test]
fn the_documented_example_lists_every_hack_and_removable_channel() -> Result<()> {
    let example = include_str!("../../../docs/recipe.example.yaml");
    let schema: serde_json::Value = serde_json::from_str(&crate::json_schema()?)?;
    for (list, enumeration) in [("hacks", "Hack"), ("remove", "RemovableChannel")] {
        let values = (schema["$defs"][enumeration]["oneOf"].as_array())
            .context("expected described values")?;
        for value in values {
            let name = value["const"].as_str().context("expected a value name")?;
            // An entry, commented out or not, may carry a trailing comment.
            let entry = format!("- {name}");
            let listed = |line: &str| {
                let line = line.trim_start_matches([' ', '#']);
                line.split(" #").next() == Some(entry.as_str())
            };
            assert!(
                example.lines().any(listed),
                "docs/recipe.example.yaml does not list {name} under {list}"
            );
        }
    }
    Ok(())
}

#[test]
fn cios_slots_and_bases_are_checked_when_the_recipe_is_read() {
    let cios = |slot: u8, base: u8| {
        format!(
            "{{{}, target: {{slot: {slot}, base: {base}, revision: 1}}}}",
            inline()
        )
    };
    let recipe = |entries: &[String]| {
        read(&format!(
            "menu: 4.3E\ntitles: {{cios: [{}]}}",
            entries.join(", ")
        ))
    };
    assert!(recipe(&[cios(249, 56), cios(250, 57)]).is_ok());
    assert!(recipe(&[cios(247, 56)]).is_err());
    assert!(recipe(&[cios(249, 55)]).is_err());
    assert!(message(recipe(&[cios(249, 56), cios(249, 57)])).contains("twice"));
}

/// The committed schema is what editors use, so it must match the types.
/// Run with `UPDATE_SCHEMA=1` to rewrite it.
#[test]
fn committed_schema_matches_the_recipe_types() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/wiiform.recipe.schema.json");
    let schema = crate::json_schema()? + "\n";
    if std::env::var_os("UPDATE_SCHEMA").is_some() {
        fs::write(&path, &schema)?;
    }
    assert!(
        fs::read_to_string(&path)? == schema,
        "docs/wiiform.recipe.schema.json is stale: run `mise run schema`"
    );
    Ok(())
}

/// A zip of `files`, with `symlinks` as (name, target) pairs.
fn zip_of(files: &[(&str, &[u8])], symlinks: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer.add_directory("apps/", options).unwrap();
    for (name, bytes) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    for (name, target) in symlinks {
        writer.add_symlink(*name, *target, options).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// The keys of a source carrying `bytes` inline, with their SHA-256.
fn inline_file(bytes: &[u8]) -> String {
    format!("inline: {}, sha256: {}", STANDARD.encode(bytes), sha(bytes))
}

/// The files a device mapping such as `{apps: …}` puts on the card.
#[test]
fn wifi_takes_its_passphrase_from_a_relative_file_or_text() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("wiiform-wifi-test-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("passphrase.txt"), "correct horse\n")?;
    fs::write(dir.join("short.txt"), "short\n")?;
    let wifi = |passphrase: &str| {
        format!(
            "nand:\n  menu: 4.3E\n  wifi: {{set: {{ssid: HomeNet, security: wpa2_aes, passphrase: {passphrase}}}}}"
        )
    };
    let profile_file = |yaml: String| -> Result<Vec<u8>> {
        let recipe = Recipe::read(yaml.as_bytes(), &dir, &store(), Collisions::default())?;
        recipe.nand.validate()?;
        match recipe.nand.wifi.context("expected a wifi section")? {
            crate::nand::wifi::Wifi::Set(profile) => profile.config(),
            crate::nand::wifi::Wifi::Keep => anyhow::bail!("expected set, not keep"),
        }
    };
    let from_file = profile_file(wifi("{file: passphrase.txt}"))?;
    assert_eq!(&from_file[2040..2053], b"correct horse");
    assert_eq!(profile_file(wifi("{text: correct horse}"))?, from_file);
    assert!(
        profile_file(wifi("{file: short.txt}")).is_err(),
        "a 5-character passphrase"
    );
    assert!(profile_file(wifi("{file: missing.txt}")).is_err());
    Ok(())
}

#[test]
fn wiimotes_need_setup_because_sysconf_carries_them() -> Result<()> {
    // Reading a recipe already checks it, so the refusal comes from `read` itself.
    let refusal = message(read("menu: 4.3E\nwiimotes: keep"));
    assert!(refusal.contains("wiimotes requires setup"), "{refusal}");
    read("menu: 4.3E\nsetup: {language: en, country: GB}\nwiimotes: keep")?;
    Ok(())
}

fn card(device: &str) -> Result<Vec<(String, Vec<u8>)>> {
    card_with(Collisions::default(), device)
}

fn card_with(collisions: Collisions, device: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let recipe = read_recipe_with(&format!("nand: {{menu: 4.3E}}\nsd: {device}"), collisions)?;
    (recipe.sd.iter())
        .flat_map(|sd| sd.files())
        .map(|(path, blob)| Ok((path.to_string(), blob.bytes()?)))
        .collect()
}

fn paths(files: &[(String, Vec<u8>)]) -> Vec<&str> {
    files.iter().map(|(path, _)| path.as_str()).collect()
}

#[test]
fn apps_find_their_folder_in_the_archive() -> Result<()> {
    let app =
        |name: &str, zip: &[u8]| card(&format!("{{apps: {{{name}: {{{}}}}}}}", inline_file(zip)));
    for (layout, files) in [
        (
            "apps/App/",
            zip_of(
                &[("apps/App/boot.dol", b"d"), ("apps/App/meta.xml", b"m")],
                &[],
            ),
        ),
        (
            "App/",
            zip_of(&[("App/boot.elf", b"d"), ("App/meta.xml", b"m")], &[]),
        ),
        (
            "root",
            zip_of(&[("BOOT.DOL", b"d"), ("meta.xml", b"m")], &[]),
        ),
        (
            "nested",
            zip_of(
                &[
                    ("x/y/App/boot.dol", b"d"),
                    ("x/y/App/meta.xml", b"m"),
                    ("__MACOSX/._x", b""),
                ],
                &[],
            ),
        ),
    ] {
        let placed = app("app", &files)?;
        assert_eq!(placed.len(), 2, "{layout}");
        assert!(
            placed.iter().any(|(path, _)| path == "/apps/app/meta.xml"),
            "{layout}"
        );
    }
    let one_folder_many_files = zip_of(
        &[
            ("a/boot.dol", b"d"),
            ("a/meta.xml", b"m"),
            ("a/boot.elf", b"e"),
        ],
        &[],
    );
    assert_eq!(app("app", &one_folder_many_files)?.len(), 3);

    for (zip, error) in [
        (
            zip_of(&[("readme.txt", b"r")], &[]),
            "no boot.dol or boot.elf",
        ),
        (
            zip_of(&[("a/boot.dol", b"d"), ("b/boot.dol", b"d")], &[]),
            "several app folders",
        ),
        (
            zip_of(&[("apps/a/boot.dol", b"d"), ("data/x", b"x")], &[]),
            "outside the app folder",
        ),
        (
            zip_of(&[], &[("apps/a/boot.dol", "/etc/passwd")]),
            "not a regular file",
        ),
        (b"not a zip".to_vec(), "expected a zip or RAR archive"),
    ] {
        assert!(message(app("app", &zip)).contains(error), "{error}");
    }
    assert!(message(app("a/b", &one_folder_many_files)).contains("single folder name"));
    assert!(message(app("a:b", &one_folder_many_files)).contains("cannot store"));
    Ok(())
}

#[test]
fn apps_take_loose_files_or_a_chosen_folder() -> Result<()> {
    let loose = card(&format!(
        "{{apps: {{Nintendont: {{files: {{boot.dol: {{{}}}, meta.xml: {{{}}}}}}}}}}}",
        inline_file(b"dol"),
        inline_file(b"xml")
    ))?;
    assert_eq!(
        paths(&loose),
        ["/apps/Nintendont/boot.dol", "/apps/Nintendont/meta.xml"]
    );
    let no_boot = format!(
        "{{apps: {{x: {{files: {{meta.xml: {{{}}}}}}}}}}}",
        inline_file(b"xml")
    );
    assert!(message(card(&no_boot)).contains("gets no boot.dol or boot.elf"));
    let hashed = format!(
        "{{apps: {{x: {{files: {{boot.dol: {{{}}}}}, sha256: {}}}}}}}",
        inline_file(b"dol"),
        sha(b"dol")
    );
    assert!(message(card(&hashed)).contains("per file"));

    // Several app folders, as in GCMM's release: folder picks one, and the
    // rest of the archive is left out.
    let release = zip_of(
        &[
            ("gcmm_1.5.2/gc/gcmm.dol", b"gc"),
            ("gcmm_1.5.2/wii/gcmm/boot.dol", b"light"),
            ("gcmm_1.5.2/wii/gcmm-dark/boot.dol", b"dark"),
            ("gcmm_1.5.2/wii/gcmm-dark/lang/fr.lang", b"fr"),
            ("gcmm_1.5.2/readme.txt", b"read me"),
        ],
        &[],
    );
    let folder = |glob: &str| {
        card(&format!(
            "{{apps: {{gcmm: {{{}, folder: '{glob}'}}}}}}",
            inline_file(&release)
        ))
    };
    let dark = ["/apps/gcmm/boot.dol", "/apps/gcmm/lang/fr.lang"];
    assert_eq!(paths(&folder("*/wii/gcmm-dark")?), dark);
    assert_eq!(paths(&folder("*/wii/gcmm-dark/")?), dark, "a trailing /");
    assert_eq!(paths(&folder("**/gcmm-dark")?), dark);
    assert!(
        message(card(&format!(
            "{{apps: {{gcmm: {{{}}}}}}}",
            inline_file(&release)
        )))
        .contains("choose one with folder")
    );
    for (glob, error) in [
        (
            "*/wii/*",
            "matches several folders (gcmm_1.5.2/wii/gcmm, gcmm_1.5.2/wii/gcmm-dark)",
        ),
        ("wii/gcmm-dark", "matches no folder"),
        ("*/gc", "gets no boot.dol"),
        ("*/wii/gcmm-dark/lang", "gets no boot.dol"),
        ("/gcmm_1.5.2/wii/gcmm", "without a leading /"),
        ("[", ""),
    ] {
        assert!(message(folder(glob)).contains(error), "{glob}");
    }
    let loose_with_folder = format!(
        "{{apps: {{x: {{files: {{boot.dol: {{{}}}}}, folder: x}}}}}}",
        inline_file(b"dol")
    );
    assert!(message(card(&loose_with_folder)).contains("takes no sha256 or folder"));
    let extract = format!(
        "{{apps: {{x: {{{}, extract: {{'**': /}}}}}}}}",
        inline_file(&release)
    );
    assert!(
        message(card(&extract)).contains("unknown field `extract`"),
        "apps no longer take extract"
    );
    Ok(())
}

#[test]
fn bundles_unpack_extract_or_copy_from_the_root() -> Result<()> {
    let release = zip_of(
        &[
            ("RVLoader_v2.1/apps/RVLoader/boot.dol", b"rvl"),
            ("RVLoader_v2.1/apps/BBLoader/boot.dol", b"rvl"),
            ("RVLoader_v2.1/rvloader/themes/main/theme.xml", b"t"),
            ("RVLoader_v2.1/LCDDriver.bit", b"lcd"),
        ],
        &[],
    );
    let bundle = |placement: &str| {
        card(&format!(
            "{{bundles: [{{{}, {placement}}}]}}",
            inline_file(&release)
        ))
    };
    assert_eq!(
        paths(&bundle(
            "extract: {'RVLoader_v2.1/apps/RVLoader/**': /apps/RVLoader/, 'RVLoader_v2.1/rvloader/**': /rvloader/, 'RVLoader_v2.1/LCDDriver.bit': /}"
        )?),
        [
            "/LCDDriver.bit",
            "/apps/RVLoader/boot.dol",
            "/rvloader/themes/main/theme.xml"
        ]
    );
    assert_eq!(bundle("unpack: /extra")?.len(), 4);
    // A versioned top folder can be a wildcard: everything before ** is dropped.
    assert_eq!(
        paths(&bundle(
            "extract: {'*/apps/RVLoader/**': /apps/RVLoader/, '*/*.bit': /}"
        )?),
        ["/LCDDriver.bit", "/apps/RVLoader/boot.dol"]
    );
    assert_eq!(
        paths(&bundle("extract: {'**/*.xml': /x/}")?),
        ["/x/RVLoader_v2.1/rvloader/themes/main/theme.xml"]
    );
    for (placement, error) in [
        ("extract: {'nothing/**': /}", "matches no file"),
        ("extract: {'**': /a/, '**/*.bit': /b/}", "matches both"),
        ("extract: {}", "at least one glob"),
        ("extract: {'[': /}", ""),
        ("unpack: /, to: x", ""),
        ("to: /", "not the root"),
        ("unpack: /, extra: 1", "unknown field"),
    ] {
        assert!(message(bundle(placement)).contains(error), "{placement}");
    }
    let copy = card(&format!(
        "{{bundles: [{{{}, to: a/b}}]}}",
        inline_file(b"x")
    ))?;
    assert_eq!(paths(&copy), ["/a/b"]);
    Ok(())
}

/// Bytes that do not compress, so a RAR member spans whatever it is cut into.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect()
}

/// A RAR archive builder holding `files`, after a folder entry and macOS
/// metadata as archivers add them.
fn rar_of(format: rars::ArchiveVersion, solid: bool, files: &[(&str, &[u8])]) -> rars::Builder {
    let mut builder = rars::Builder::new(format).solid(solid);
    builder
        .add_directory(b"RVLoader_v2.1".to_vec(), None, None)
        .unwrap();
    for (name, bytes) in files {
        builder
            .add_bytes(name.as_bytes().to_vec(), bytes.to_vec(), None, None)
            .unwrap();
    }
    builder
        .add_bytes(
            b"__MACOSX/RVLoader_v2.1/._x".to_vec(),
            b"m".to_vec(),
            None,
            None,
        )
        .unwrap();
    builder
}

#[test]
fn bundles_unpack_rar_archives_like_zips() -> Result<()> {
    let theme = b"<theme/>".repeat(500);
    let loader = noise(5000);
    let files: [(&str, &[u8]); 4] = [
        ("RVLoader_v2.1/apps/RVLoader/boot.dol", &loader),
        ("RVLoader_v2.1/apps/BBLoader/boot.dol", b"bbl"),
        ("RVLoader_v2.1/rvloader/themes/main/theme.xml", &theme),
        ("RVLoader_v2.1/LCDDriver.bit", b"lcd"),
    ];
    for format in [
        rars::ArchiveVersion::Rar29,
        rars::ArchiveVersion::Rar50,
        rars::ArchiveVersion::Rar70,
    ] {
        for solid in [false, true] {
            let rar = rar_of(format, solid, &files).to_bytes()?;
            let case = format!("{format:?}, solid {solid}");
            let bundle = |placement: &str| {
                card(&format!(
                    "{{bundles: [{{{}, {placement}}}]}}",
                    inline_file(&rar)
                ))
            };
            let unpacked = bundle("unpack: /extra")?;
            assert_eq!(unpacked.len(), files.len(), "{case}");
            for (name, bytes) in files {
                assert_eq!(
                    contents(&unpacked, &format!("/extra/{name}")),
                    bytes,
                    "{case}"
                );
            }
            assert_eq!(
                paths(&bundle(
                    "extract: {'*/apps/RVLoader/**': /apps/RVLoader/, '*/*.bit': /}"
                )?),
                ["/LCDDriver.bit", "/apps/RVLoader/boot.dol"],
                "{case}"
            );
            // Releases read whole, such as RVLoader's or d2x's, take RAR archives too.
            assert_eq!(
                crate::archive::files_where(&rar, |name| name.ends_with(".bit"))?,
                [("RVLoader_v2.1/LCDDriver.bit".to_owned(), b"lcd".to_vec())],
                "{case}"
            );
        }
    }
    Ok(())
}

#[test]
fn rar_archives_refuse_what_cannot_be_placed() -> Result<()> {
    let refused = |rar: &[u8]| {
        message(card(&format!(
            "{{bundles: [{{{}, unpack: /}}]}}",
            inline_file(rar)
        )))
    };
    let mut encrypted = rar_of(rars::ArchiveVersion::Rar50, false, &[("a", b"secret")]);
    encrypted.set_entry_encryption(b"a", Some(b"password".to_vec()), None)?;
    assert!(refused(&encrypted.to_bytes()?).contains("RAR entry a is encrypted"));

    let mut linked = rar_of(rars::ArchiveVersion::Rar50, false, &[("a", b"x")]);
    linked.add_unix_symlink(b"link".to_vec(), b"a".to_vec(), false, None, None)?;
    assert!(refused(&linked.to_bytes()?).contains("archive entry link is not a regular file"));

    let volumes = rar_of(
        rars::ArchiveVersion::Rar50,
        false,
        &[("big", &noise(20_000))],
    )
    .volume_size(Some(8192))
    .build_volumes(None)?;
    assert!(refused(&volumes[0]).contains("RAR entry big spans several volumes"));

    let mut empty = rars::Builder::new(rars::ArchiveVersion::Rar50);
    empty.add_directory(b"folder".to_vec(), None, None)?;
    assert!(refused(&empty.to_bytes()?).contains("the archive holds no files"));

    assert!(refused(b"neither zip nor RAR").contains("expected a zip or RAR archive"));
    Ok(())
}

#[test]
fn a_failing_bundle_is_named_by_its_source() {
    let error = |bundle: &str| message(card(&format!("{{bundles: [{{{bundle}}}]}}")));
    assert!(error("path: ./missing.cfg, to: a").contains("bundle path ./missing.cfg: "));
    assert!(
        error("url: 'https://example.invalid/x.zip', unpack: /")
            .contains("bundle url https://example.invalid/x.zip: sha256 is required for a url"),
    );
    // A long inline file shows the start of its base64, as written in the recipe.
    assert!(
        error(&format!("{}, to: /", inline_file(b"a long inline file")))
            .contains("bundle inline YSBsb25nIGlu…: "),
    );
}

#[test]
fn device_files_must_not_collide() -> Result<()> {
    let to = |bytes: &[u8], path: &str| format!("{{{}, to: '{path}'}}", inline_file(bytes));
    let bundles = |entries: &[String]| {
        card_with(
            Collisions::Error,
            &format!("{{bundles: [{}]}}", entries.join(", ")),
        )
    };
    assert!(message(bundles(&[to(b"one", "a/b"), to(b"two", "A/B")])).contains("different files"));
    bundles(&[to(b"same", "a/b"), to(b"same", "a/b")])?;
    assert!(
        message(bundles(&[to(b"one", "a"), to(b"two", "a/b")]))
            .contains("both a file and a directory")
    );
    let app_and_bundle = format!(
        "{{apps: {{x: {{files: {{boot.dol: {{{}}}}}}}}}, bundles: [{}]}}",
        inline_file(b"dol"),
        to(b"other", "apps/X/BOOT.DOL")
    );
    assert!(message(card_with(Collisions::Error, &app_and_bundle)).contains("different files"));
    for reserved in ["nand.bin", "/KEYS.BIN"] {
        assert!(message(bundles(&[to(b"x", reserved)])).contains("NAND and its keys"));
    }
    bundles(&[to(b"x", "backup/nand.bin")])?;
    // usb has no NAND at its root.
    let usb = read_recipe(&format!(
        "nand: {{menu: 4.3E}}\nusb: {{bundles: [{}]}}",
        to(b"x", "nand.bin")
    ))?;
    assert_eq!(usb.usb.context("expected usb")?.files().len(), 1);
    Ok(())
}

#[test]
fn github_sources_use_the_release_digest_or_a_given_hash() -> Result<()> {
    const ASSET: &[u8] = b"release asset";
    let entry = |sha256: &str| {
        format!(
            "{{bundles: [{{github: {{repo: owner/app, tag: v1.0, asset: app.dol}}, {sha256} to: apps/app/boot.dol}}]}}"
        )
    };
    let read = |entry: String, digest: Option<String>| {
        with_fetch(
            move |url, _| match url {
                "https://api.github.com/repos/owner/app/releases/tags/v1.0" => {
                    Ok(serde_json::to_vec(
                        &serde_json::json!({"assets": [{"name": "app.dol", "digest": digest}]}),
                    )?)
                }
                "https://github.com/owner/app/releases/download/v1.0/app.dol" => Ok(ASSET.to_vec()),
                _ => panic!("unexpected download of {url}"),
            },
            || card(&entry),
        )
    };
    let published = Some(format!("sha256:{}", sha(ASSET)));
    assert_eq!(read(entry(""), published.clone())?[0].1, ASSET);
    assert_eq!(
        read(entry(&format!("sha256: {},", sha(ASSET))), None)?[0].1,
        ASSET
    );
    assert!(message(read(entry(""), None)).contains("sha256 is required"));
    let wrong = format!("sha256: {},", sha(b"other"));
    assert!(message(read(entry(&wrong), published)).contains("SHA-256"));
    let bad_repo =
        "{bundles: [{github: {repo: owner, tag: v1.0, asset: app.dol}, to: a}]}".to_owned();
    assert!(message(read(bad_repo, None)).contains("owner/name"));
    Ok(())
}

/// The git object hash of a file, as a commit's tree records it.
fn git_blob_sha1(bytes: &[u8]) -> String {
    use sha1::Digest;
    let mut digest = sha1::Sha1::new();
    digest.update(format!("blob {}\0", bytes.len()).as_bytes());
    digest.update(bytes);
    hex::encode(digest.finalize())
}

#[test]
fn github_files_are_checked_against_their_commit() -> Result<()> {
    const DOL: &[u8] = b"loader dol";
    const META: &[u8] = b"<app/>";
    let listings = std::rc::Rc::new(std::cell::Cell::new(0));
    // Each case lists its own commit: listings are kept per commit.
    let read = |commit: &str, apps: &str, served: &'static [u8]| {
        let (listings, commit_url) = (listings.clone(), commit.to_owned());
        let blob = |path: &str, bytes: &[u8]| {
            serde_json::json!({"path": path, "mode": "100644", "type": "blob",
                "sha": git_blob_sha1(bytes), "size": bytes.len()})
        };
        let tree = serde_json::json!({"truncated": false, "tree": [
            {"path": "loader", "mode": "040000", "type": "tree", "sha": "11".repeat(20)},
            blob("loader/loader.dol", DOL),
            blob("nintendont/meta.xml", META),
            {"path": "link", "mode": "120000", "type": "blob", "sha": "22".repeat(20), "size": 4},
        ]});
        with_fetch(
            move |url, _| {
                let raw =
                    format!("https://raw.githubusercontent.com/FIX94/Nintendont/{commit_url}/");
                if url
                    == format!(
                        "https://api.github.com/repos/FIX94/Nintendont/git/trees/{commit_url}?recursive=1"
                    )
                {
                    listings.set(listings.get() + 1);
                    return Ok(serde_json::to_vec(&tree)?);
                }
                match url.strip_prefix(&raw) {
                    Some("loader/loader.dol") => Ok(served.to_vec()),
                    Some("nintendont/meta.xml") => Ok(META.to_vec()),
                    _ => panic!("unexpected download of {url}"),
                }
            },
            || card(&format!("{{apps: {{Nintendont: {{files: {{{apps}}}}}}}}}")),
        )
    };
    let file = |commit: &str, path: &str, extra: &str| {
        format!(
            "{{github_file: {{repo: FIX94/Nintendont, commit: {commit}, path: {path}}}{extra}}}"
        )
    };
    // One listing serves every file of a commit, which an anchor can name
    // once, and no sha256 is needed.
    let commit = "7a183459939653cb7bcf59ab137c2758a9f9fae0";
    let apps = format!(
        "boot.dol: {}, meta.xml: {}",
        file(&format!("&nintendont {commit}"), "loader/loader.dol", ""),
        file("*nintendont", "nintendont/meta.xml", "")
    );
    let files = read(commit, &apps, DOL)?;
    assert_eq!(
        files,
        [
            ("/apps/Nintendont/boot.dol".to_owned(), DOL.to_vec()),
            ("/apps/Nintendont/meta.xml".to_owned(), META.to_vec()),
        ]
    );
    assert_eq!(listings.get(), 1);

    // A given sha256 must be the file's too.
    let commit = "7a183459939653cb7bcf59ab137c2758a9f9fae1";
    let pinned = |sha256: &str| {
        format!(
            "boot.dol: {}",
            file(commit, "loader/loader.dol", &format!(", sha256: {sha256}"))
        )
    };
    assert_eq!(read(commit, &pinned(&sha(DOL)), DOL)?[0].1, DOL);
    let wrong = |commit: &str, sha256: &str| {
        let pinned = format!(
            "boot.dol: {}",
            file(commit, "loader/loader.dol", &format!(", sha256: {sha256}"))
        );
        message(read(commit, &pinned, DOL))
    };
    let unknown = sha(b"no file has this SHA-256");
    let refusal = wrong("7a183459939653cb7bcf59ab137c2758a9f9fae2", &unknown);
    assert!(refusal.contains("does not match its SHA-256"), "{refusal}");
    // A file another source stored under that SHA-256 is not taken either.
    const STORED: &[u8] = b"stored by a bundle";
    card(&format!(
        "{{bundles: [{{{}, to: stored.bin}}]}}",
        inline_file(STORED)
    ))?;
    let refusal = wrong("7a183459939653cb7bcf59ab137c2758a9f9fae5", &sha(STORED));
    assert!(
        refusal.contains("is not the one the commit records"),
        "{refusal}"
    );

    // A download that is not the commit's file is refused.
    let commit = "7a183459939653cb7bcf59ab137c2758a9f9fae3";
    let apps = format!("boot.dol: {}", file(commit, "loader/loader.dol", ""));
    let refusal = message(read(commit, &apps, b"tampered!!"));
    assert!(
        refusal.contains("does not match the file the commit records"),
        "{refusal}"
    );

    for (path, error) in [
        ("missing.dol", "has no file missing.dol"),
        ("loader", "loader in the FIX94/Nintendont commit"),
        ("link", "is a symbolic link"),
        ("../x", "a repository path is"),
        ("a//b", "a repository path is"),
    ] {
        let commit = "7a183459939653cb7bcf59ab137c2758a9f9fae4";
        let apps = format!("boot.dol: {}", file(commit, path, ""));
        let refusal = message(read(commit, &apps, DOL));
        assert!(refusal.contains(error), "{path}: {refusal}");
    }
    // Only a full commit hash pins the file.
    let short = format!("boot.dol: {}", file("7a18345", "loader/loader.dol", ""));
    let refusal = message(read("7a18345", &short, DOL));
    assert!(refusal.contains("full 40-digit hash"), "{refusal}");
    Ok(())
}

#[test]
fn github_files_take_the_repository_path_and_can_name_their_branch() -> Result<()> {
    const DOL: &[u8] = b"forwarder";
    const COMMIT: &str = "0eb2244f711e6ab5eab78518ba236306c362c753";
    // The status GitHub gives when comparing each branch with the commit.
    let read = |entry: &str| {
        let tree = serde_json::json!({"truncated": false, "tree": [
            {"path": "USBLoaderGX_forwarder[UNEO]_Wii.dol", "mode": "100644", "type": "blob",
             "sha": git_blob_sha1(DOL), "size": DOL.len()},
        ]});
        with_fetch(
            move |url, _| {
                let api = "https://api.github.com/repos/wiidev/usbloadergx/";
                let compared =
                    |status: &str| Ok(serde_json::to_vec(&serde_json::json!({"status": status}))?);
                match url.strip_prefix(api) {
                    Some(rest) if rest.starts_with("git/trees/") => Ok(serde_json::to_vec(&tree)?),
                    Some(rest) if rest.starts_with("compare/updates...") => compared("identical"),
                    Some(rest) if rest.starts_with("compare/feature/old...") => compared("behind"),
                    Some(rest) if rest.starts_with("compare/enhanced...") => compared("diverged"),
                    _ if url
                        == format!(
                            "https://raw.githubusercontent.com/wiidev/usbloadergx/{COMMIT}/USBLoaderGX_forwarder%5BUNEO%5D_Wii.dol"
                        ) =>
                    {
                        Ok(DOL.to_vec())
                    }
                    _ => panic!("unexpected download of {url}"),
                }
            },
            || {
                card(&format!(
                    "{{apps: {{forwarder: {{files: {{boot.dol: {{github_file: {entry}}}}}}}}}}}"
                ))
            },
        )
    };
    let entry = |path: &str, branch: &str| {
        format!("{{repo: wiidev/usbloadergx, commit: {COMMIT}, path: \"{path}\"{branch}}}")
    };
    // Brackets are part of the name: the URL is encoded for it.
    let path = "USBLoaderGX_forwarder[UNEO]_Wii.dol";
    assert_eq!(read(&entry(path, ""))?[0].1, DOL);
    let encoded = message(read(&entry("USBLoaderGX_forwarder%5BUNEO%5D_Wii.dol", "")));
    assert!(encoded.contains("not URL-encoded"), "{encoded}");

    // A branch the commit is on, or that moved past it, is accepted.
    for branch in ["updates", "feature/old"] {
        let files = read(&entry(path, &format!(", branch: {branch}")))?;
        assert_eq!(files[0].1, DOL, "{branch}");
    }
    let elsewhere = message(read(&entry(path, ", branch: enhanced")));
    assert!(
        elsewhere.contains("is not on the branch enhanced"),
        "{elsewhere}"
    );
    let odd = message(read(&entry(path, ", branch: \"a b\"")));
    assert!(odd.contains("unsupported branch name"), "{odd}");
    Ok(())
}

#[test]
fn exclusive_hacks_each_have_one_key_taking_one_value() -> Result<()> {
    // The hacks that exclude each other are not list entries: each group is a key.
    for hacks in [
        "[no_background_music]",
        "[usb_gecko_report]",
        "[force_disc_ios249]",
    ] {
        let result = read(&format!("menu: 4.3E\npriiloader: {{hacks: {hacks}}}"));
        assert!(message(result).contains("unknown variant"), "{hacks}");
    }
    for setting in [
        "background_music: [no_background_music, no_sfx_and_background_music]",
        "usb_gecko: [usb_gecko_report, usb_gecko_report_geckoos]",
        "force_disc_ios: [force_disc_ios249, force_disc_ios250]",
    ] {
        let result = read(&format!("menu: 4.3E\npriiloader: {{{setting}}}"));
        assert!(result.is_err(), "{setting}");
    }
    let config = read(
        "menu: 4.3E\npriiloader: {hacks: [remove_ios16_disc_error, fix_480p], background_music: no_sfx_and_background_music, usb_gecko: usb_gecko_report_geckoos, force_disc_ios: force_disc_ios249}",
    )?
    .priiloader
    .context("expected Priiloader settings")?;
    assert_eq!(config.hacks, [Hack::RemoveIos16DiscError, Hack::Fix480p]);
    assert_eq!(
        config.background_music,
        Some(BackgroundMusic::NoSfxAndBackgroundMusic)
    );
    assert_eq!(config.usb_gecko, Some(UsbGecko::UsbGeckoReportGeckoOs));
    assert_eq!(config.force_disc_ios, Some(DiscIos::ForceDiscIos249));
    Ok(())
}

#[test]
fn a_flat_recipe_is_refused() {
    assert!(message(read_recipe("menu: 4.3E")).contains("unknown field `menu`"));
}

#[test]
fn ios_come_from_nus_by_slot_and_version() -> Result<()> {
    let titles = read("menu: 4.3E\ntitles: {ios: [{slot: 9, version: 1034}]}")?.titles;
    assert_eq!(titles.ios[0].title_id().as_u64(), 0x0000_0001_0000_0009);
    assert_eq!(titles.ios[0].version, 1034);
    for ios in [
        "{slot: 2, version: 1}",
        "{slot: 254, version: 1}",
        "{slot: 9}",
        "{slot: 9, version: 1, sha256: x}",
    ] {
        assert!(
            read(&format!("menu: 4.3E\ntitles: {{ios: [{ios}]}}")).is_err(),
            "{ios}"
        );
    }
    let cios = format!(
        "{{{}, target: {{slot: 249, base: 56, revision: 1}}}}",
        inline()
    );
    let both = read(&format!(
        "menu: 4.3E\ntitles: {{ios: [{{slot: 249, version: 1}}], cios: [{cios}]}}"
    ));
    assert!(message(both).contains("IOS slot 249 twice"));
    assert!(
        read("menu: 4.3E\ntitles: [{path: a.wad}]").is_err(),
        "the old list is refused"
    );
    assert!(
        read("menu: 4.3E\ncios: []").is_err(),
        "cios moved under titles"
    );
    Ok(())
}

/// A d2x release holding `map` and the modules named in `modules`.
fn d2x_release(map: &str, modules: &[&str]) -> Vec<u8> {
    let files: Vec<(String, Vec<u8>)> =
        std::iter::once(("apps/d2x/ciosmaps.xml".to_owned(), map.as_bytes().to_vec()))
            .chain(modules.iter().map(|name| {
                (
                    format!("apps/d2x/d2x-test/{name}.app"),
                    name.as_bytes().to_vec(),
                )
            }))
            .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    zip_of(&refs, &[])
}

const MAP: &str = r#"<ciosmaps ciosgroupscount="1"><ciosgroup name="d2x-test" version="1" basescount="2">
  <base ios="56" version="5661"><content id="0x1f"><patch offset="0x4" size="2" originalbytes="0x01,0x02" newbytes="0xaa,0xbb"/></content>
    <content id="0x10"/><content id="0x25" module="EHCI" tmdmoduleid="3"/><content id="0x26" module="ES" tmdmoduleid="-1"/></base>
  <base ios="57" version="5918"/></ciosgroup></ciosmaps>"#;

#[test]
fn d2x_maps_become_builds_for_the_chosen_base() -> Result<()> {
    use crate::nand::titles::cios::d2x;
    let build = d2x::build(&d2x_release(MAP, &["EHCI", "ES"]), 56)?;
    assert_eq!(build.base_version, 5661);
    assert_eq!(build.patches.len(), 1);
    assert_eq!((build.patches[0].cid, build.patches[0].offset), (0x1f, 4));
    assert_eq!(
        (&*build.patches[0].original, &*build.patches[0].replacement),
        (&[1, 2][..], &[0xaa, 0xbb][..])
    );
    assert_eq!(
        build.modules,
        [
            Module {
                cid: 0x25,
                position: Some(3),
                bytes: b"EHCI".to_vec()
            },
            Module {
                cid: 0x26,
                position: None,
                bytes: b"ES".to_vec()
            },
        ]
    );
    assert_eq!(
        d2x::build(&d2x_release(MAP, &["EHCI", "ES"]), 57)?.modules,
        []
    );
    for (release, base, error) in [
        (d2x_release(MAP, &["EHCI", "ES"]), 38, "supports 56, 57"),
        (
            d2x_release(MAP, &["EHCI"]),
            56,
            "lacks apps/d2x/d2x-test/ES.app",
        ),
        (
            d2x_release(
                &MAP.replace("</ciosgroup>", "</ciosgroup><ciosgroup name=\"b\"/>"),
                &[],
            ),
            56,
            "2 cIOS groups",
        ),
        (
            d2x_release(&MAP.replace("size=\"2\"", "size=\"3\""), &["EHCI", "ES"]),
            56,
            "does not match its size",
        ),
        (zip_of(&[("readme.txt", b"x")], &[]), 56, "one ciosmaps.xml"),
    ] {
        assert!(
            message(d2x::build(&release, base)).contains(error),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn cios_entries_are_prebuilt_or_built_from_d2x() -> Result<()> {
    let release = d2x_release(MAP, &["EHCI", "ES"]);
    let d2x = format!("d2x: {{{}}}", inline_file(&release));
    let target = "target: {slot: 249, base: 56, revision: 65535}";
    let cios = |fields: &str| read(&format!("menu: 4.3E\ntitles: {{cios: [{{{fields}}}]}}"));
    let built = cios(&format!("{d2x}, {target}"))?;
    assert!(
        matches!(&built.titles.cios[0].kind, CiosKind::Built(build) if build.base_version == 5661)
    );
    for (fields, error) in [
        (
            format!("{d2x}, sha256: {}, {target}", sha(&release)),
            "inside `d2x`",
        ),
        (
            format!("url: 'https://example.com/cios.wad', {target}"),
            "sha256 is required for a url",
        ),
        (format!("{d2x}, {}, {target}", inline()), ""),
        (format!("{d2x}, {target}, extra: 1"), "unknown field"),
    ] {
        assert!(message(cios(&fields)).contains(error), "{fields}");
    }
    Ok(())
}

#[test]
fn bootmii_is_an_empty_mapping_that_priiloader_autoboot_requires() -> Result<()> {
    assert!(read("menu: 4.3E\nbootmii: {}")?.bootmii.is_some());
    assert!(read("menu: 4.3E")?.bootmii.is_none());
    assert!(read("menu: 4.3E\nbootmii: {extra: 1}").is_err());
    let autoboot = "menu: 4.3E\npriiloader: {autoboot: bootmii_ios}";
    assert!(message(read(autoboot)).contains("requires the bootmii key"));
    read(&format!("{autoboot}\nbootmii: {{}}"))?;
    Ok(())
}

#[test]
fn a_device_download_is_stored_by_digest_and_fetched_once() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static FETCHES: AtomicUsize = AtomicUsize::new(0);
    let payload = vec![0x5a; 0x3001];
    let device = format!(
        "{{bundles: [{{url: https://example.com/pkg.bin, sha256: {}, to: a/pkg.bin}}]}}",
        sha(&payload)
    );
    let fetch = {
        let payload = payload.clone();
        move |url: &str, _: usize| {
            assert_eq!(url, "https://example.com/pkg.bin");
            FETCHES.fetch_add(1, Ordering::SeqCst);
            Ok(payload.clone())
        }
    };
    let first = with_fetch(fetch.clone(), || card(&device))?;
    assert_eq!(first, [("/a/pkg.bin".to_owned(), payload.clone())]);
    let second = with_fetch(fetch, || card(&device))?;
    assert_eq!(second, first);
    assert_eq!(
        FETCHES.load(Ordering::SeqCst),
        1,
        "the stored copy is reused"
    );
    Ok(())
}

#[test]
fn a_download_that_does_not_match_is_not_stored() -> Result<()> {
    let expected = vec![0x6b; 0x3002];
    let device = format!(
        "{{bundles: [{{url: https://example.com/pkg.bin, sha256: {}, to: a/pkg.bin}}]}}",
        sha(&expected)
    );
    let error = with_fetch(|_, _| Ok(vec![0x00; 0x3002]), || card(&device))
        .expect_err("a different download must be refused");
    assert!(format!("{error:#}").contains("does not match its SHA-256"));
    assert!(
        !store().join(sha(&expected)).exists(),
        "nothing unverified is kept"
    );
    Ok(())
}

#[test]
fn device_files_larger_than_fat32_allows_are_refused() -> Result<()> {
    use crate::blob::Blob;
    let path = |name: &str| crate::device::CardPath::try_from(name.to_owned());
    let large = Blob::File {
        path: std::path::PathBuf::from("unused"),
        size: 0x1_0000_0000,
    };
    let small = Blob::File {
        path: std::path::PathBuf::from("unused"),
        size: 0xffff_ffff,
    };
    let fits = [(path("a/small")?, small.clone())].into_iter().collect();
    device::check_fat32(&fits)?;
    let too_big = [(path("a/large")?, large)].into_iter().collect();
    let error = device::check_fat32(&too_big).expect_err("4 GiB and more is refused");
    assert!(format!("{error:#}").contains("a/large"));
    Ok(())
}

#[test]
fn collisions_are_settled_in_recipe_order_by_the_flag() -> Result<()> {
    let to = |bytes: &[u8], path: &str| format!("{{{}, to: '{path}'}}", inline_file(bytes));
    let pair = |first: &[u8], second: &[u8]| {
        format!("{{bundles: [{}, {}]}}", to(first, "a/b"), to(second, "A/B"))
    };
    // Overwrite is the default: the later entry wins, under the later spelling.
    assert_eq!(
        card(&pair(b"one", b"two"))?,
        [("/A/B".to_owned(), b"two".to_vec())]
    );
    assert_eq!(
        card_with(Collisions::Overwrite, &pair(b"one", b"two"))?,
        [("/A/B".to_owned(), b"two".to_vec())]
    );
    // Keep-first: the earlier entry stays, whichever order the files come in.
    assert_eq!(
        card_with(Collisions::KeepFirst, &pair(b"one", b"two"))?,
        [("/a/b".to_owned(), b"one".to_vec())]
    );
    assert_eq!(
        card_with(Collisions::KeepFirst, &pair(b"two", b"one"))?,
        [("/a/b".to_owned(), b"two".to_vec())]
    );
    // Error: identical copies are fine, different ones stop the build.
    assert_eq!(
        card_with(Collisions::Error, &pair(b"same", b"same"))?,
        [("/a/b".to_owned(), b"same".to_vec())]
    );
    assert!(
        message(card_with(Collisions::Error, &pair(b"one", b"two"))).contains("different files")
    );
    Ok(())
}

#[test]
fn entries_are_downloaded_in_recipe_order() -> Result<()> {
    use std::sync::{Arc, Mutex};
    // A download's bytes are its name, so each digest is known up front. Names
    // carry the prefix because the store is shared by the tests of a process.
    let name_of = |url: &str| {
        url.trim_start_matches("https://example.com/")
            .trim_end_matches(".bin")
            .to_owned()
    };
    let device = |prefix: &str, apps_first: bool| {
        let url = |name: &str| format!("https://example.com/{prefix}{name}.bin");
        let bundle = |name: &str| {
            format!(
                "{{url: {}, sha256: {}, to: '{name}.bin'}}",
                url(name),
                sha(format!("{prefix}{name}").as_bytes())
            )
        };
        let app = format!(
            "{{files: {{boot.dol: {{url: {}, sha256: {}}}}}}}",
            url("dol"),
            sha(format!("{prefix}dol").as_bytes())
        );
        let bundles = format!("bundles: [{}, {}]", bundle("first"), bundle("second"));
        let apps = format!("apps: {{alpha: {app}}}");
        match apps_first {
            true => format!("{{{apps}, {bundles}}}"),
            false => format!("{{{bundles}, {apps}}}"),
        }
    };
    let downloads = |device: &str| -> Result<Vec<String>> {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        with_fetch(
            move |requested: &str, _| {
                seen.lock().unwrap().push(name_of(requested));
                Ok(name_of(requested).into_bytes())
            },
            || card(device),
        )?;
        let order = requests.lock().unwrap().clone();
        Ok(order)
    };
    assert_eq!(
        downloads(&device("bundles-", false))?,
        ["bundles-first", "bundles-second", "bundles-dol"]
    );
    assert_eq!(
        downloads(&device("apps-", true))?,
        ["apps-dol", "apps-first", "apps-second"]
    );
    Ok(())
}

#[test]
fn each_colliding_file_gets_one_notice_naming_its_sources() -> Result<()> {
    let to = |bytes: &[u8], path: &str| format!("{{{}, to: '{path}'}}", inline_file(bytes));
    let notices = |collisions: Collisions, entries: &[String]| -> Result<Vec<String>> {
        let yaml = format!(
            "nand: {{menu: 4.3E}}\nsd: {{bundles: [{}]}}",
            entries.join(", ")
        );
        Ok(read_recipe_with(&yaml, collisions)?.collision_notices())
    };
    let entries = [
        to(b"one", "a/b"),
        to(b"two", "A/B"),
        to(b"three", "a/B"),
        to(b"four", "a/c"),
    ];
    // One notice for the file, however many entries wrote it: the last one wins.
    assert_eq!(
        notices(Collisions::Overwrite, &entries)?,
        ["sd: /a/B: from bundle inline dGhyZWU= replaces bundle inline b25l, bundle inline dHdv"]
    );
    assert_eq!(
        notices(Collisions::KeepFirst, &entries)?,
        [
            "sd: /a/b: kept from bundle inline b25l; bundle inline dHdv, bundle inline dGhyZWU= ignored"
        ]
    );
    // Error only reports what it refuses; identical copies say nothing.
    assert!(notices(Collisions::Error, &entries).is_err());
    assert!(notices(Collisions::Error, &[to(b"same", "x"), to(b"same", "x")])?.is_empty());
    assert!(notices(Collisions::Overwrite, &[to(b"x", "p")])?.is_empty());
    Ok(())
}

/// The files a `usb` mapping such as `{rvloader: …}` puts on the drive.
fn usb(device: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let recipe = read_recipe(&format!("nand: {{menu: 4.3E}}\nusb: {device}"))?;
    (recipe.usb.iter())
        .flat_map(|usb| usb.files())
        .map(|(path, blob)| Ok((path.to_string(), blob.bytes()?)))
        .collect()
}

/// The contents of the file at `path`, which must be among `files`.
fn contents<'a>(files: &'a [(String, Vec<u8>)], path: &str) -> &'a [u8] {
    files
        .iter()
        .find(|(name, _)| name == path)
        .map(|(_, bytes)| bytes.as_slice())
        .unwrap_or_else(|| panic!("{path} is not on the device"))
}

#[test]
fn bootmii_ini_holds_the_keys_it_is_given() -> Result<()> {
    let files = card("{bootmii: {video: ntsc, autoboot: hbc, boot_delay: 5}}")?;
    assert_eq!(
        contents(&files, "/bootmii/bootmii.ini"),
        b"VIDEO=NTSC\nAUTOBOOT=HBC\nBOOTDELAY=5\n"
    );
    let files = card("{bootmii: {video: progressive}}")?;
    assert_eq!(
        contents(&files, "/bootmii/bootmii.ini"),
        b"VIDEO=PROGRESSIVE\n"
    );
    Ok(())
}

#[test]
fn bootmii_needs_a_key_and_the_sd_card() {
    let refused = |device: &str| message(read_recipe(&format!("nand: {{menu: 4.3E}}\n{device}")));
    assert!(refused("sd: {bootmii: {}}").contains("sets no key"));
    // The usb mapping has no bootmii key at all.
    assert!(refused("usb: {bootmii: {video: ntsc}}").contains("unknown field `bootmii`"));
}

#[test]
fn rvloader_writes_only_the_settings_given_per_game() -> Result<()> {
    let files =
        usb("{rvloader: {games: {RHAP01: {bluetooth: true, usb_saves: false, wifi: auto}}}}")?;
    assert_eq!(
        contents(&files, "/rvloader/configs/RHAP01.cfg"),
        b"Enable_WiFi = 2\nEnable_Bluetooth = 1\nEnable_USB_saves = 0\n"
    );
    Ok(())
}

#[test]
fn rvloader_values_are_the_numbers_the_loader_reads() -> Result<()> {
    let files = usb(
        "{rvloader: {games: {RHAP01: {wifi: off, padread_mode: redirect, deflicker_mode: on_high, cheats_hooktype: axnextframe}}}}",
    )?;
    assert_eq!(
        contents(&files, "/rvloader/configs/RHAP01.cfg"),
        b"Enable_WiFi = 0\nPADRead_Mode = 2\nDeflicker_Mode = 5\nCheats_Hooktype = 7\n"
    );
    let files = usb(
        "{rvloader: {games: {GALE01: {video_mode: ntsc, language: auto, max_pads: 2, video_width: 640}}}}",
    )?;
    assert_eq!(
        contents(&files, "/rvloader/configs/GALE01.cfg"),
        b"Video_mode = 65540\nLanguage = -1\nMax_Pads = 2\nVideo_Width = 640\n"
    );
    Ok(())
}

#[test]
fn rvloader_refuses_bad_ids_settings_and_the_sd_card() {
    let refused = |device: &str| message(read_recipe(&format!("nand: {{menu: 4.3E}}\n{device}")));
    assert!(
        refused("usb: {rvloader: {games: {rhap01: {bluetooth: true}}}}")
            .contains("is not a game ID")
    );
    assert!(
        refused("usb: {rvloader: {games: {ABC: {bluetooth: true}}}}").contains("is not a game ID")
    );
    assert!(refused("usb: {rvloader: {games: {}}}").contains("lists no games"));
    assert!(refused("usb: {rvloader: {games: {RHAP01: {}}}}").contains("sets no key"));
    assert!(
        refused("usb: {rvloader: {games: {RHAP01: {bluetoth: true}}}}").contains("unknown field")
    );
    assert!(
        refused("usb: {rvloader: {games: {GALE01: {max_pads: 5}}}}").contains("max_pads is 1 to 4")
    );
    assert!(
        refused("usb: {rvloader: {games: {GALE01: {video_width: 800}}}}")
            .contains("video_width is 0")
    );
    // The sd mapping has no rvloader key at all.
    assert!(
        refused("sd: {rvloader: {games: {RHAP01: {bluetooth: true}}}}")
            .contains("unknown field `rvloader`")
    );
    // The YAML reader refuses a repeated key before the recipe is read.
    assert!(
        refused(
            "usb: {rvloader: {games: {RHAP01: {bluetooth: true}, RHAP01: {bluetooth: false}}}}"
        )
        .contains("duplicate mapping key")
    );
}

#[test]
fn generated_settings_collide_like_any_device_file() -> Result<()> {
    let recipe = read_recipe(&format!(
        "nand: {{menu: 4.3E}}\nusb:\n  rvloader: {{games: {{RHAP01: {{bluetooth: true}}}}}}\n  bundles:\n    - {{{}, to: /rvloader/configs/RHAP01.cfg}}\n",
        inline_file(b"own settings")
    ))?;
    let usb = recipe.usb.expect("usb is set");
    assert_eq!(usb.notices().len(), 1, "{:?}", usb.notices());
    assert!(usb.notices()[0].contains("/rvloader/configs/RHAP01.cfg"));
    assert!(usb.notices()[0].contains("bundle inline b3duIHNldHRp…"));
    assert_eq!(usb.files().len(), 1);
    Ok(())
}

#[test]
fn rvloader_config_writes_only_the_keys_given() -> Result<()> {
    let theme = inline_file(b"theme");
    let files = usb(&format!(
        "{{rvloader: {{config: {{theme: main, wii_load_screen: spinning_disc}}}}, bundles: [{{{theme}, to: /rvloader/themes/main/theme.txt}}]}}"
    ))?;
    assert_eq!(
        contents(&files, "/rvloader/config.cfg"),
        b"theme = \"main\"\nWiiLoadScreen = 1\n"
    );
    let files = usb(
        "{rvloader: {config: {wii_load_screen: verbose}, games: {RHAP01: {bluetooth: true}}}}",
    )?;
    assert_eq!(
        contents(&files, "/rvloader/config.cfg"),
        b"WiiLoadScreen = 0\n"
    );
    assert_eq!(
        contents(&files, "/rvloader/configs/RHAP01.cfg"),
        b"Enable_Bluetooth = 1\n"
    );
    Ok(())
}

#[test]
fn rvloader_config_needs_its_theme_on_the_drive_and_a_valid_name() {
    let refused = |device: &str| message(read_recipe(&format!("nand: {{menu: 4.3E}}\n{device}")));
    assert!(refused("usb: {rvloader: {config: {theme: main}}}").contains("holds no files"));
    assert!(
        refused("usb: {rvloader: {config: {theme: \"../x\"}}}").contains("not a theme folder name")
    );
    assert!(refused("usb: {rvloader: {config: {}}}").contains("sets no key"));
    assert!(refused("usb: {rvloader: {}}").contains("none of config, games and saves"));
    assert!(refused("usb: {rvloader: {games: {}}}").contains("lists no games"));
}

/// `bytes` xz-compressed, as `inline_xz` takes them.
fn xz(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap()
}

#[test]
fn inline_xz_holds_a_compressed_file() -> Result<()> {
    let file = b"compressible ".repeat(400);
    let packed = xz(&file);
    assert!(packed.len() < file.len() / 10);
    let bundle = |compressed: &[u8], sha256: &str| {
        card(&format!(
            "{{bundles: [{{inline_xz: {}, sha256: {sha256}, to: a/b}}]}}",
            STANDARD.encode(compressed)
        ))
    };
    assert_eq!(
        bundle(&packed, &sha(&file))?,
        [("/a/b".to_owned(), file.clone())]
    );
    // The SHA-256 is the decompressed file's.
    assert!(message(bundle(&packed, &sha(&packed))).contains("does not match its SHA-256"));
    // A file already stored under its SHA-256 is not decompressed again, so
    // this check needs a file of its own.
    let other = b"never stored ".repeat(300);
    let trailing = [&xz(&other)[..], b"x"].concat();
    assert!(message(bundle(&trailing, &sha(&other))).contains("bytes after its xz stream"));
    assert!(
        message(bundle(b"not xz", &sha(b"label check"))).contains(&format!(
            "bundle inline_xz {}: ",
            STANDARD.encode(b"not xz")
        ))
    );
    // Without a SHA-256, as a local file may be given.
    let unpinned = card(&format!(
        "{{bundles: [{{inline_xz: {}, to: c}}]}}",
        STANDARD.encode(&packed)
    ))?;
    assert_eq!(unpinned, [("/c".to_owned(), file.clone())]);
    // Apps take a compressed archive the same way.
    let zip = zip_of(&[("apps/App/boot.dol", b"dol")], &[]);
    let app = card(&format!(
        "{{apps: {{App: {{inline_xz: {}, sha256: {}}}}}}}",
        STANDARD.encode(xz(&zip)),
        sha(&zip)
    ))?;
    assert_eq!(paths(&app), ["/apps/App/boot.dol"]);
    Ok(())
}

/// A data.bin as the Wii Menu writes it for `title`: a banner, then
/// `entries` as (name, permissions, data, or `None` for a folder).
fn data_bin(title: u64, entries: &[(&str, u8, Option<&[u8]>)]) -> Vec<u8> {
    use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::NoPadding};
    use md5::{Digest, Md5};

    use crate::save::wii::{MD5_BLANKER, SD_IV, SD_KEY};
    let encrypt = |iv: [u8; 16], data: &mut [u8]| {
        let length = data.len();
        cbc::Encryptor::<aes::Aes128>::new(&SD_KEY.into(), &iv.into())
            .encrypt_padded::<NoPadding>(data, length)
            .unwrap();
    };
    let banner_size = 0x72A0_usize;
    let mut header = vec![0u8; 0xF0C0];
    header[0..8].copy_from_slice(&title.to_be_bytes());
    header[8..12].copy_from_slice(&(banner_size as u32).to_be_bytes());
    header[0x0C] = 0x3C;
    for (index, byte) in header[0x20..0x20 + banner_size].iter_mut().enumerate() {
        *byte = (index % 249) as u8;
    }
    header[0x0E..0x1E].copy_from_slice(&MD5_BLANKER);
    let md5 = Md5::digest(&header);
    header[0x0E..0x1E].copy_from_slice(&md5);
    encrypt(SD_IV, &mut header);

    let mut files = Vec::new();
    for (index, (name, permissions, data)) in entries.iter().enumerate() {
        let mut file = vec![0u8; 0x80];
        file[0..4].copy_from_slice(&0x03AD_F17E_u32.to_be_bytes());
        let size = data.map_or(0, <[u8]>::len);
        file[4..8].copy_from_slice(&(size as u32).to_be_bytes());
        file[8] = *permissions;
        file[0x0A] = if data.is_some() { 1 } else { 2 };
        file[0x0B..0x0B + name.len()].copy_from_slice(name.as_bytes());
        let iv = [index as u8 + 1; 16];
        file[0x50..0x60].copy_from_slice(&iv);
        if let Some(data) = data {
            let mut padded = data.to_vec();
            padded.resize(size.next_multiple_of(0x40), 0);
            encrypt(iv, &mut padded);
            file.extend(padded);
        }
        files.extend(file);
    }
    let mut backup = vec![0u8; 0x80];
    backup[0..4].copy_from_slice(&0x70_u32.to_be_bytes());
    backup[4..8].copy_from_slice(&0x426B_0001_u32.to_be_bytes());
    backup[0x0C..0x10].copy_from_slice(&(entries.len() as u32).to_be_bytes());
    backup[0x10..0x14].copy_from_slice(&(files.len() as u32).to_be_bytes());
    backup[0x1C..0x20].copy_from_slice(&(files.len() as u32 + 0x3C0).to_be_bytes());
    [header, backup, files, vec![0; 0x3C0]].concat()
}

/// One save entry: its path, access and data.
type SavedEntry = (String, [crate::save::Access; 3], Option<Vec<u8>>);

/// The title and entries of a recipe's one NAND save.
fn titled_save(saves: &str) -> Result<(u64, Vec<SavedEntry>)> {
    let nand = read(&format!("menu: 4.3E\nsaves: {saves}"))?;
    let saves = nand.saves.expect("the recipe has saves");
    let (_, save) = saves.iter().next().expect("one save");
    let entries = (save.entries().iter())
        .map(|entry| (entry.path.clone(), entry.access, entry.data.clone()))
        .collect();
    Ok((save.title_id().as_u64(), entries))
}

/// The entries of a recipe's one NAND save.
fn nand_save(saves: &str) -> Result<Vec<SavedEntry>> {
    titled_save(saves).map(|(_, entries)| entries)
}

#[test]
fn wii_saves_decode_data_bin() -> Result<()> {
    use crate::save::{
        Access::{None as No, Read, ReadWrite},
        id::{TitleType, WiiDiscId},
    };
    let rksys = noise(0x2BC0);
    let bin = data_bin(
        0x0001_0000_524D_4350,
        &[
            ("rksys.dat", 0x34, Some(&rksys)),
            ("dir", 0x3C, None),
            ("dir/a", 0x30, Some(b"a")),
        ],
    );
    let save = |id: &str, bytes: &[u8]| {
        nand_save(&format!(
            "{{{id}: {{data_bin: {{{}}}}}}}",
            inline_file(bytes)
        ))
    };
    let entries = save("RMCP01", &bin)?;
    assert_eq!(
        (entries.iter())
            .map(|(path, access, _)| (path.as_str(), *access))
            .collect::<Vec<_>>(),
        [
            ("banner.bin", [ReadWrite, ReadWrite, No]),
            ("dir", [ReadWrite, ReadWrite, No]),
            ("dir/a", [ReadWrite, No, No]),
            ("rksys.dat", [ReadWrite, Read, No]),
        ]
    );
    assert_eq!(entries[0].2.as_ref().map(Vec::len), Some(0x72A0));
    assert_eq!(entries[1].2, None);
    assert_eq!(entries[2].2.as_deref(), Some(&b"a"[..]));
    assert_eq!(entries[3].2.as_deref(), Some(&rksys[..]));

    let id = WiiDiscId::try_from("RMCP01".to_owned())?;
    assert_eq!(id.title_id(TitleType::Disc).as_u64(), 0x0001_0000_524D_4350);
    assert_eq!(
        id.title_id(TitleType::GameChannel).as_u64(),
        0x0001_0004_524D_4350
    );
    assert_eq!(id.group_id(), 0x3031);
    let got = message(save("RSBE01", &bin));
    assert!(
        got.contains("save RSBE01: data.bin is the save of title 00010000524d4350, not of the disc game RSBE01"),
        "{got}"
    );
    // Mario Kart Wii is a game-channel title: the data.bin says so.
    let channel_game = data_bin(0x0001_0004_524D_4350, &[("rksys.dat", 0x34, Some(b"r"))]);
    let (title, _) = titled_save(&format!(
        "{{RMCP01: {{data_bin: {{{}}}}}}}",
        inline_file(&channel_game)
    ))?;
    assert_eq!(title, 0x0001_0004_524D_4350);
    let channel = data_bin(0x0001_0001_524D_4350, &[("a", 0x30, Some(b"a"))]);
    assert!(
        message(save("RMCP01", &channel)).contains("title 00010001524d4350, not of the disc game")
    );
    let mut damaged = bin.clone();
    damaged[0x100] ^= 1;
    assert!(message(save("RMCP01", &damaged)).contains("fails its header check"));
    let mut bad_entry = bin.clone();
    bad_entry[0xF140] ^= 1;
    assert!(message(save("RMCP01", &bad_entry)).contains("entry 0 has a damaged header"));
    assert!(message(save("RMCP01", &bin[..bin.len() - 0x400])).contains("ends inside"));
    let long = data_bin(
        0x0001_0000_524D_4350,
        &[("thirteen_char", 0x30, Some(b"x"))],
    );
    assert!(message(save("RMCP01", &long)).contains("NAND names are 1 to 12"));
    let orphan = data_bin(0x0001_0000_524D_4350, &[("missing/x", 0x30, Some(b"x"))]);
    assert!(message(save("RMCP01", &orphan)).contains("the save has no folder missing"));
    assert!(
        message(read(
            "menu: 4.3E\nsaves: {RMCP: {data_bin: {inline: eA==}}}"
        ))
        .contains("not a Wii disc ID")
    );
    Ok(())
}

#[test]
fn wii_saves_take_the_banner_folder_of_an_archive() -> Result<()> {
    let save = |files: &[(&str, &[u8])]| {
        nand_save(&format!(
            "{{RMCP01: {{files: {{archive: {{{}}}}}}}}}",
            inline_file(&zip_of(files, &[]))
        ))
    };
    let entries = save(&[
        ("RMCP01/banner.bin", b"b"),
        ("RMCP01/rksys.dat", b"r"),
        ("RMCP01/sub/deeper/x", b"x"),
    ])?;
    assert_eq!(
        (entries.iter())
            .map(|(path, access, data)| (path.as_str(), *access, data.is_some()))
            .collect::<Vec<_>>(),
        [
            ("banner.bin", [crate::save::Access::ReadWrite; 3], true),
            ("rksys.dat", [crate::save::Access::ReadWrite; 3], true),
            ("sub", [crate::save::Access::ReadWrite; 3], false),
            ("sub/deeper", [crate::save::Access::ReadWrite; 3], false),
            ("sub/deeper/x", [crate::save::Access::ReadWrite; 3], true),
        ]
    );
    assert_eq!(save(&[("banner.bin", b"b")])?.len(), 1);
    let archive = inline_file(&zip_of(&[("banner.bin", b"b")], &[]));
    let title = |extra: &str| {
        titled_save(&format!(
            "{{RMCP01: {{files: {{archive: {{{archive}}}{extra}}}}}}}"
        ))
    };
    assert_eq!(title("")?.0, 0x0001_0000_524D_4350);
    assert_eq!(
        title(", title_type: game_channel")?.0,
        0x0001_0004_524D_4350
    );
    assert!(message(title(", title_type: channel")).contains("unknown variant"));
    assert!(message(title(", extra: 1")).contains("unknown field"));
    for (files, error) in [
        (&[("rksys.dat", &b"r"[..])][..], "holds no banner.bin"),
        (
            &[("a/banner.bin", b"b"), ("b/banner.bin", b"b")],
            "several saves (banner.bin in /a/, /b/)",
        ),
        (
            &[("a/banner.bin", b"b"), ("other", b"o")],
            "other is outside the save's folder (/a/)",
        ),
        (
            &[("banner.bin", b"b"), ("thirteen_char", b"x")],
            "NAND names are 1 to 12",
        ),
    ] {
        let got = message(save(files));
        assert!(got.contains(error), "{error}: {got}");
    }
    Ok(())
}

/// A `.gci` save of `blocks` blocks: a directory entry naming it, then data.
fn gci(code: &str, name: &str, blocks: u16) -> Vec<u8> {
    let mut entry = vec![0u8; 0x40];
    entry[0..4].copy_from_slice(code.as_bytes());
    entry[4..6].copy_from_slice(b"01");
    entry[6] = 0xFF;
    entry[8..8 + name.len()].copy_from_slice(name.as_bytes());
    // Where the save sat on the card it was copied from.
    entry[0x36..0x38].copy_from_slice(&0x1234_u16.to_be_bytes());
    entry[0x38..0x3A].copy_from_slice(&blocks.to_be_bytes());
    let data =
        (0..usize::from(blocks) * 0x2000).map(|index| (index % 251) as u8 ^ name.as_bytes()[0]);
    entry.into_iter().chain(data).collect()
}

/// A GameCube card's checksum pair over `bytes`, computed independently of
/// the card code.
fn card_checksums(bytes: &[u8]) -> [u8; 4] {
    let (mut sum, mut inverted) = (0u16, 0u16);
    for &word in bytes.as_chunks::<2>().0 {
        let word = u16::from_be_bytes(word);
        sum = sum.wrapping_add(word);
        inverted = inverted.wrapping_add(!word);
    }
    let fix = |value: u16| if value == 0xFFFF { 0 } else { value };
    let [a, b] = fix(sum).to_be_bytes();
    let [c, d] = fix(inverted).to_be_bytes();
    [a, b, c, d]
}

/// Checks the card's header, directory and block-map checksums.
fn assert_card_sealed(card: &[u8]) {
    assert_eq!(card_checksums(&card[..0x1FC]), card[0x1FC..0x200]);
    for directory in [0x2000, 0x4000] {
        assert_eq!(
            card_checksums(&card[directory..directory + 0x1FFC]),
            card[directory + 0x1FFC..directory + 0x2000]
        );
    }
    for map in [0x6000, 0x8000] {
        assert_eq!(
            card_checksums(&card[map + 4..map + 0x2000]),
            card[map..map + 4]
        );
    }
}

#[test]
fn gamecube_cards_are_nintendont_cards() -> Result<()> {
    use crate::save::{
        gamecube::{MemoryCard, card_of},
        id::GcGameId,
    };
    let game = GcGameId::try_from("GALE".to_owned())?;
    let blank = MemoryCard::nintendont(&game);
    let card = blank.bytes();
    assert_eq!(card.len(), 0x80000);
    // Nintendont writes one 64 KiB window over the whole card.
    assert!(
        card.chunks(0x10000)
            .all(|window| window == &card[..0x10000])
    );
    assert_eq!(card[..0x14], [0; 0x14]);
    assert_eq!(
        card[0x14..0x26],
        [
            0x17, 0xCA, 0x2A, 0x85, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0
        ]
    );
    assert!(card[0x26..0x1FC].iter().all(|&byte| byte == 0xFF));
    assert!(card[0x2000..0x3FFA].iter().all(|&byte| byte == 0xFF));
    assert_eq!(card[0x3FFA..0x3FFC], [0, 0]);
    assert_eq!(card[0x5FFA..0x5FFC], [0, 1]);
    assert_eq!(card[0x6004..0x600A], [0, 0, 0, 59, 0, 4]);
    assert_eq!(card[0x8004..0x800A], [0, 1, 0, 59, 0, 4]);
    assert_card_sealed(card);
    let japanese = MemoryCard::nintendont(&GcGameId::try_from("GALJ".to_owned())?);
    assert_eq!(japanese.bytes()[0x1C..0x26], [0, 0, 0, 2, 0, 0, 0, 4, 0, 1]);
    assert_card_sealed(japanese.bytes());

    let first = gci("GALE", "SuperSmashBros0110290334", 11);
    let second = gci("GALE", "other", 3);
    let card = card_of(&game, &[&first, &second])?;
    assert_card_sealed(card.bytes());
    let bytes = card.bytes();
    assert_eq!(bytes[0x6006..0x600A], [0, 45, 0, 18]);
    assert_eq!(bytes[0x8006..0x800A], [0, 45, 0, 18]);
    let read_back = card.gci_files();
    let relocated = |gci: &[u8], first_block: u16| {
        let mut moved = gci.to_vec();
        moved[0x36..0x38].copy_from_slice(&first_block.to_be_bytes());
        moved
    };
    assert_eq!(read_back, [relocated(&first, 5), relocated(&second, 16)]);

    let refused = |files: &[&[u8]]| message(card_of(&game, files));
    assert!(
        refused(&[&first, &first]).contains("GALE/SuperSmashBros0110290334 is on the card twice")
    );
    assert!(refused(&[&gci("GALE", "huge", 60)]).contains("needs 60 blocks, and the card has 59"));
    assert!(refused(&[&first[..first.len() - 1]]).contains("not the 11 blocks it lists"));
    assert!(
        message(read_recipe(
            "nand: {menu: 4.3E}\nusb: {rvloader: {saves: {gc: {GAL: []}}}}"
        ))
        .contains("not a GameCube game ID")
    );
    Ok(())
}

#[test]
fn rvloader_saves_land_where_rvloader_and_nintendont_read_them() -> Result<()> {
    let wii = zip_of(&[("banner.bin", b"b"), ("sub/rksys.dat", b"r")], &[]);
    let melee = gci("GALE", "SuperSmashBros0110290334", 2);
    let files = usb(&format!(
        "{{rvloader: {{saves: {{wii: {{RMCP01: {{files: {{archive: {{{}}}, title_type: game_channel}}}}, RSBE01: {{files: {{archive: {{{}}}}}}}}}, gc: {{GALE: [{{{}}}]}}}}}}}}",
        inline_file(&wii),
        inline_file(&wii),
        inline_file(&melee)
    ))?;
    assert_eq!(
        paths(&files),
        [
            "/rvloader/Hiidra/emunand/title/00010000/52534245/data/banner.bin",
            "/rvloader/Hiidra/emunand/title/00010000/52534245/data/sub/rksys.dat",
            "/rvloader/Hiidra/emunand/title/00010004/524d4350/data/banner.bin",
            "/rvloader/Hiidra/emunand/title/00010004/524d4350/data/sub/rksys.dat",
            "/saves/GALE.raw",
        ]
    );
    assert_eq!(contents(&files, "/saves/GALE.raw").len(), 0x80000);
    assert!(message(usb("{rvloader: {saves: {}}}")).contains("neither wii nor gc saves"));
    Ok(())
}

/// The folders a USB device holds even when empty.
fn usb_folders(device: &str) -> Result<Vec<String>> {
    let recipe = read_recipe(&format!("nand: {{menu: 4.3E}}\nusb: {device}"))?;
    Ok((recipe.usb.iter())
        .flat_map(|usb| usb.folders())
        .map(ToString::to_string)
        .collect())
}

/// RVLoader's ES makes a title's folders only when its data folder is
/// missing, and needs content/ to store the disc's TMD: a save brings them.
#[test]
fn rvloader_wii_saves_bring_the_title_folders() -> Result<()> {
    let save = data_bin(0x0001_0004_524D_4350, &[("empty", 0x3C, None)]);
    let save = format!(
        "{{rvloader: {{saves: {{wii: {{RMCP01: {{data_bin: {{{}}}}}}}}}}}}}",
        inline_file(&save)
    );
    assert_eq!(
        usb_folders(&save)?,
        [
            "/rvloader/Hiidra/emunand/ticket/00010004",
            "/rvloader/Hiidra/emunand/title/00010004/524d4350/content",
            "/rvloader/Hiidra/emunand/title/00010004/524d4350/data",
            "/rvloader/Hiidra/emunand/title/00010004/524d4350/data/empty",
        ]
    );
    let clash = format!(
        "{{bundles: [{{{}, to: /rvloader/Hiidra/emunand/ticket}}], {}",
        inline_file(b"x"),
        &save[1..]
    );
    assert!(
        message(usb(&clash)).contains(
            "/rvloader/Hiidra/emunand/ticket/00010004 must be a folder, but /rvloader/Hiidra/emunand/ticket is a file"
        )
    );
    Ok(())
}
