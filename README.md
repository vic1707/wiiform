# Wiiform

Wiiform builds a new Wii NAND from a decrypted console seed and a declarative
recipe. The C++ core owns NAND and WiiQt operations. All three Rust commands
call that core in-process through direct CXX bindings. Qt types stay inside the native
implementation. The public C++ headers use standard-library types and
project-owned value types.

The command suite contains `wiiform` for recipe builds, `wii-nand` for editing
an existing image into a new file, and `wii-seed` for extracting a seed to
stdout. Rust owns the NAND buffer and publishes files after the native
operation succeeds.

## Build from a checkout

Install the pinned tools and build from the repository root.

```sh
mise install
mise run build
mise run test
```

`mise run build` builds the C++ library with xmake, then the Rust commands with
Cargo, and puts them in `build/bin/`. `mise tasks` lists the tasks; they are
all defined in `mise-tasks.toml`.

```sh
build/bin/wiiform --help
build/bin/wii-nand --help
build/bin/wii-seed --help
```

Or let mise build first and run a command directly (arguments after `--` go to
the command):

```sh
mise run wiiform -- --help
mise run wii-nand -- inspect-sysconf NAND
mise run wii-seed -- BACKUP
```

### Host dependencies

| Provided by     | Requirements                                                                             |
| --------------- | ---------------------------------------------------------------------------------------- |
| mise            | Xmake, CMake, Rust and Cargo, rustfmt, and Clippy                                        |
| Xmake and Cargo | Pinned WiiQt and locked Rust crates                                                      |
| Host            | Git, a C++20 compiler and linker, make, and a Qt SDK with qmake, Qt Core, and Qt Network |

On macOS, install Xcode Command Line Tools and Homebrew's `qt@5`; xmake finds
it by itself. On Debian or Ubuntu, install `build-essential`, `git`,
`qtbase5-dev`, and `qt5-qmake`, then run `QT_ROOT_DIR=/usr mise run build`.
Set `QT_ROOT_DIR` for any other SDK location.
A first build retrieves dependencies if the caches are empty.

## Recipe build

A recipe has two keys: `nand`, the image to build, and the optional `sd`, files
for the SD card. The NAND keys described below (`menu`, `setup`, `titles`,
`hbc`, `priiloader`, `rvloader`, ...) all sit under `nand`. See the
[example recipe](docs/recipe.example.yaml) and its
[editor schema](docs/wiiform.recipe.schema.json). Run `mise run schema` to
regenerate the schema from the Rust recipe model; the tests fail when it is stale. A WAD entry names exactly
one source: `path` for a local file (relative to the recipe), `url` for an
HTTPS download, `inline` for the file as base64 text, `inline_xz` for the
file xz-compressed then base64 (`xz -c FILE | base64`; its `sha256` is the
decompressed file's), `github: {repo, tag, asset}` for a release asset, or
`github_file: {repo, commit, path}` for a file of a repository at a commit.
`sha256`, the SHA-256 of the exact file, is checked whenever it is given.
It is required for a `url`, and for a `github` asset whose release states no
digest (GitHub records one for assets uploaded since June 2025; a given
`sha256` must agree with it). A `path`, `inline` or `inline_xz` file needs none: the recipe
already names or holds those bytes. The schema flags a `url` without `sha256`;
a `github` asset's digest is only known once its release is looked up.
A `github_file` needs no `sha256` either: wiiform lists the commit's files
through the GitHub API (one request per commit) and checks the download
against the git hash the commit records for the file, so a given `sha256` must
match that file too. `commit` is the full 40-digit hash, since a branch or tag
could move. `path` is the file's path as the repository lists it, brackets and
spaces included (wiiform URL-encodes it; quote it in YAML when it holds
brackets). The optional `branch` names the branch the commit must be on, any
branch, such as `updates`: one more request checks that the branch is the
commit or has moved past it, and the file still comes from the commit. Several files of
one commit can share the hash through a YAML anchor, which keeps a version bot
updating it in one place:

```yaml
Nintendont:
  files:
    boot.dol:
      github_file: { repo: FIX94/Nintendont, commit: &nintendont 7a183459939653cb7bcf59ab137c2758a9f9fae0, path: loader/loader.dol }
    meta.xml:
      github_file: { repo: FIX94/Nintendont, commit: *nintendont, path: nintendont/meta.xml }
```

Without `sha256` there is nothing to look a stored copy up by, so the file is
downloaded on every build; give `sha256` to keep it in `WIIFORM_CACHE`.
Where the recipe reads one file into memory (Priiloader's `file.dol`, the
`rvloader` and `d2x` releases, saves and `.gci` files), `member` takes that
file out of the archive (zip or RAR) the source names, by its path as the
archive lists it. `sha256` is then the archive's:
`{url: https://…/booter.zip, sha256: …, member: uneoboot.dol}`.
Reading a recipe loads, downloads and checks every file it names, before the
build starts.
The recipe supports 4.3E, 4.3U, and 4.3J, along with allowlisted
channel removal, initial setup, display settings, and Priiloader settings and named hacks. Set setup country
codes using uppercase ISO alpha-2 values such as `GB`, `US`, and `JP`.

URL sources work for channel and cIOS WADs alike. Downloads use system TLS
trust, follow up to five HTTPS redirects, and wait at most 30 seconds to
connect; a large download may take as long as it needs. WADs keep the size of a
NAND as their limit. Use a local `path` or `inline` for a network-free build.
`WIIFORM_NUS_OFFLINE` controls only Nintendo title downloads.

WiiQt's own diagnostic messages are hidden; set `WIIFORM_QT_MESSAGES=1` to see
them when investigating a failure.

`titles` groups what gets installed by kind:

- **`channels`:** WADs of channels, Virtual Console and WiiWare titles and app
  channels. They must be Nintendo-signed, unless `allow_unsigned: true` permits
  an unsigned downloadable channel. IOS WADs are refused here.
- **`ios`:** Nintendo IOS, downloaded from NUS by `slot` and `version`, like
  the stock titles. Stock 4.3 already has every IOS it ships, so `{slot: 9, version: 1034}` (the Ocarina of Time dependency) only verifies IOS9.
- **`cios`:** d2x cIOS, built or prebuilt; see [cIOS](#cios).

Every title is installed when absent. An exact installed match is verified and
reported with a warning; a different installed title or an incomplete one
stops the build. `wii-nand install-wad` writes a byte-identical copy to the
requested output when it verifies a match, and still takes any WAD, IOS
included.

```sh
wiiform --seed console.seed.yaml --recipe recipe.yaml \
  --output prepared-console \
  [--boot-policy stock|preserve-source] [--menu 4.3E|4.3U|4.3J]
```

Downloads last only as long as the build by default: Nintendo titles stay in
memory, and the recipe's files wait in a temporary directory removed with the
build. To reuse verified downloads across builds, set `WIIFORM_CACHE` to a
directory; online builds create it. It holds the Nintendo titles, only files
that pass Wii title signature and content checks, and in `files/` the recipe's
verified downloads, by SHA-256. For repeatable offline builds (including CI),
also set `WIIFORM_NUS_OFFLINE=1`: a Nintendo title missing from the cache then
fails the build.

The output must be a new directory. A successful build publishes it whole:
`sd/` holds `nand.bin` and its matching BootMii `keys.bin` (where BootMii
restores from) together with the recipe's `sd` files, and `usb/` holds the
recipe's `usb` files when it has any. Copy the contents of `sd/` to the card's
root and those of `usb/` to the drive's. A `setup` mapping completes
first-run setup. It requires the console's `language` and `country`; the
nickname, sensor bar and display options under `setup.display` default to a
factory-fresh Wii's values. Omit `setup` or set it to `null` to run the Wii
setup wizard. The build prints an `info:` line for each setup or Priiloader
value the recipe leaves out, such as
`info: nand.setup.nickname defaults to Wii`; sections left out, empty lists
and safety switches left off are not reported.
Pair Wii Remotes
again after restoring a prepared image.

Every image also gets the WiiConnect24 files the Wii Menu creates the first
time a console starts (`/shared2/wc24`). Games that use WiiConnect24 need them:
without them Mario Kart Wii cannot create a save. They are factory-clean
copies, so the console has no Wii number until the Wii Menu generates one on
its first start. `tools/wc24-first-boot.py` makes the embedded files from a
console's dump; see `wiiform-cli/src/first_boot.rs`.

The commands carry the pinned Priiloader app and hack definitions.
`tools/priiloader-extract.py` (`mise run priiloader`) rebuilds them from
Priiloader's release; CI checks them with `mise run check:priiloader`.
Use `priiloader: {}` to install with pinned defaults.
Settings sit directly under `priiloader`, and `hacks` lists the hacks to
enable. Each application replaces the settings and disables unlisted hacks.
Every Wii hack Priiloader 0.10.0 defines for 4.3 is available, following
Priiloader's
[hack list](https://github.com/DacoTaco/priiloader/blob/master/docs/HACKSLIST.md).
[`docs/recipe.example.yaml`](docs/recipe.example.yaml) lists them all, and so
does the schema: an editor shows every hack with what it does when hovering
`hacks` (and every channel when hovering `remove`).
`wii-nand install-priiloader --help` describes them too.
Three groups of hacks exclude each other, so each is its own key taking one
value: `background_music` (the two music hacks), `usb_gecko` (the two USB Gecko
hacks) and `force_disc_ios` (the four "run disc games under IOS" hacks). Every
other hack goes in `hacks`, and combines with any of them.

`file` gives Priiloader its boot file, the executable it keeps on the NAND
(`main.bin`) and starts where `autoboot` or `return_to` is `file`, or from its
menu. Autobooting USB Loader GX through its UNEO forwarder channel looks
like this; the booter launches channel `UNEO`, so `titles.channels` must
install that forwarder:

```yaml
priiloader:
  autoboot: file
  return_to: autoboot
  file:
    dol:
      url: https://downloads.sourceforge.net/project/usbloadergx/Releases/Forwarders%20dols/UNEO%20Channel%20Booter%20for%20Priiloader.zip
      sha256: 0a46cbcbdbaebb5a7b929b85da4ea3538ac8f567374e086cb9d33fcc3f219a5f # the zip's
      member: uneoboot.dol
    hardware_access: false # true for an app whose meta.xml has <ahb_access/>
```

- `dol` takes any source, with `sha256` as for WADs, or one `member` of an
  archive, and must be a DOL of at most 32 MiB.
- `autoboot: file` and `return_to: file` require `file`. `rvloader` installs
  its own boot file, so it rules `file` out.
- The NAND keeps that copy: updating the app on the SD card does not change
  what Priiloader starts. A forwarder DOL that loads the app from the card
  avoids that.

### Homebrew Channel

```yaml
hbc:
  reborn:
    version: "1.16.0"
```

Give `version` as a semantic version. Wiiform looks up the corresponding
GitHub release and downloads its retail OHBC WAD. It verifies the GitHub
asset’s SHA-256 by default. Add `sha256` under `reborn` to pin the exact WAD
in your recipe: it is the hash of the `-OHBC.wad` file, not of the `boot.dol`
inside the release.
`WIIFORM_NUS_OFFLINE` governs Nintendo downloads only. [HBC Reborn releases](https://github.com/Monsterray/hbc-reborn/releases)

```yaml
hbc:
  custom:
    path: wads/my-homebrew-channel.wad
    sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
```

A custom WAD takes any source, with `sha256` as for other WADs. Wiiform validates the package and checks its
title ID against the Homebrew Channel IDs recognized by Priiloader before
writing it. The title installs before Priiloader settings are applied, so
`autoboot: homebrew_channel` can use it.

### BootMii

BootMii runs from the SD card's `/bootmii/` folder (`armboot.bin` and
`ppcboot.elf`) and starts in one of two ways:

- **As boot2**, on consoles that allow it: at power-on. It lives in the boot
  area, which `--boot-policy preserve-source` keeps as the backup has it.
- **As IOS** (IOS254): when the Homebrew Channel ("Launch BootMii") or
  Priiloader (`autoboot: bootmii_ios`, or its menu) starts it. This is the only
  way into BootMii on consoles that can't run it as boot2.

```yaml
nand:
  bootmii: {}
sd:
  bundles:
    - url: https://example.com/bootmii-sd-files.zip # /bootmii/armboot.bin and ppcboot.elf
      sha256: "…"
      unpack: /
```

`bootmii: {}` installs BootMii as IOS from the seed:

- **Where it comes from:** `wii-seed` captures it from the backup when the
  HackMii Installer put it there (it does so on every console it sets up, boot2
  ones included). There is no other source: it isn't on NUS, and the HackMii
  Installer may not be redistributed.
- **Seeds:** take the backup after running HackMii and regenerate the seed;
  re-running HackMii updates the IOS.
- **Versions:** any version is accepted. Like the Homebrew Channel, wiiform
  recognizes BootMii by the `BM` marker in its TMD (for example `BM1.5`), not by
  the TMD's title version, which did not change between BootMii 1.3 and 1.5.
- **Checks:** the seed's `bootmii` section records what the backup showed:
  `boot2` (`state`: `detected`, `stock` or `unknown`, and its `version` when
  detected) and `ios` (BootMii as IOS with its `version`, or `null`). With
  `bootmii`:
  - BootMii as IOS in the seed: installed; the build notes it when the console
    also runs BootMii as boot2.
  - None, but BootMii as boot2: a warning, and the build goes on without it
    (boot2 still reaches BootMii; a system update can delete the IOS).
  - Neither: the build stops, since BootMii would be unreachable.
  - A seed from an earlier layout: the build stops and asks to regenerate it.
- **Without the key:** wiiform leaves BootMii alone. The image keeps Nintendo's
  IOS254 stub, so a recipe can return a console to stock.
- **SD files:** these stay an explicit `sd` bundle.

### RVLoader

```yaml
setup: 
  language: en
  country: GB
  display: { progressive: true, pal60: true } # display is needed only for vga.

priiloader: {}
rvloader:
  release:
    github: &rvloader { repo: Aurelio92/RVLoader, tag: v2.1, asset: RVLoader_v2.1.zip }
    sha256: &rvloader_sha256 "31802b749b1658e45a402264d378f7a5b738abf8a4183cf1eb527551d811b404"
  patch_out_wifi: true
  vga: true
```

`rvloader` does offline what RVLoader's Wii-side installer does:

- `release` is the RVLoader release archive, upstream's or a fork's, from any
  source with `sha256` as for WADs (the hash above is 2.1's; a GitHub asset
  uploaded since June 2025 needs none). Wiiform takes two files from it: the
  bootloader, which the installer `apps/RVLoader/installer.dol` carries as
  data, and the replacement Wi-Fi driver `rvloader/Hiidra/modules/wd.bin`,
  which must be the one the installer carries. The installer carries other
  DOLs too; the bootloader is the one that names itself ("RVLoader
  bootloader"), and a release where that is not exactly one DOL is refused.
- The bootloader becomes Priiloader's boot file, started with hardware access.
  Priiloader's `autoboot` is set to that file and `return_to` to autoboot.
- IOS236, IOS240 and IOS241 receive copies of IOS36, IOS58 and IOS80 without
  the stock Wi-Fi modules. IOS236's kernel is patched: fakesigning,
  ES_Identify, ISFS permissions and downgrades.
- IOS36, IOS58 and IOS80 are reinstalled the same way, without Wi-Fi only with
  `patch_out_wifi` (the installer's "Patch out WiFi").
- Every one of these IOS keeps only the stock title's shared modules, gets
  version 65535 and is fakesigned, as the installer does on a console. The
  stock IOS come from NUS, like the other Nintendo titles.
- `vga` is the installer's "Enable VGA": it writes the flag file the bootloader
  looks for. It requires `setup.display.progressive`, and `pal60` on 4.3E,
  because the installer turns those on. Component video stops working.

RVLoader is started by Priiloader, so `rvloader` requires a `priiloader`
section without `autoboot` and `return_to`; the other Priiloader settings and
`hacks` apply as usual. The bootloader loads `apps/RVLoader/boot.dol` from a
USB drive: put the same release on the drive with a `usb` bundle (see below;
YAML anchors let both name it once, as `github: *rvloader` and
`sha256: *rvloader_sha256`), or unpack it there yourself.

RVLoader and the Wii Menu keep separate titles. RVLoader lists the WADs in the
drive's `vc/` and `channels/` folders (GameCube games in `games/`, Wii discs in
`wbfs/`) and installs a WAD into an emulated NAND on the drive
(`rvloader/Hiidra/emunand/`) when it first launches it. Titles from the
recipe's `titles` stay on the console's NAND: they appear in the Wii Menu,
which RVLoader opens from its house button, but not in RVLoader's lists.

On an existing image, `wii-nand install-priiloader IN OUT --rvloader RELEASE
--rvloader-sha256 HASH [--patch-out-wifi] [--vga]`, with RELEASE a local path or
an HTTPS URL of the archive,
does the same. Its `--vga` writes only the flag: the image's settings must
already enable 480p. Re-running it with the same options leaves the image
unchanged; changing `--patch-out-wifi` on an image that already has the RVLoader
IOS fails, because IOS36, IOS58 and IOS80 are no longer stock.

Booting RVLoader from a prepared image has not yet been confirmed on a console.

### SD card and USB drive

```yaml
sd:
  apps: # Each key is the folder apps/<key>/.
    usbloader_gx:
      github: { repo: wiidev/usbloadergx, tag: v4.0-r1283, asset: usbloadergx_r1283.zip }
    riivolution:
      url: https://aerialx.github.io/rvlution.net/riivolution.zip
      sha256: "…"
    Nintendont:
      files:
        boot.dol: { url: "https://raw.githubusercontent.com/FIX94/Nintendont/COMMIT/loader/loader.dol", sha256: "…" }
  bundles:
    - github: { repo: Fledge68/WiiFlow_Lite, tag: v5.6.2, asset: wiiflow_v5.6.2.zip }
      unpack: /
usb:
  bundles:
    - github: { repo: Aurelio92/RVLoader, tag: v2.1, asset: RVLoader_v2.1.zip }
      sha256: "…"
      extract:
        "*/apps/RVLoader/**": /apps/RVLoader/
        "*/rvloader/**": /rvloader/
```

`sd` and `usb` take the same two keys. Every file names one source, with
`sha256` as for WADs: `path`, `url` and `inline` work as for WADs, and
`github` takes a release asset by `repo`, `tag` and exact `asset` name.

`sd` also takes `bootmii`, which writes `/bootmii/bootmii.ini` (BootMii never
writes it): `video` (`ntsc`, `pal50`, `pal60` or `progressive`), `autoboot`
(`hbc` or `sysmenu`) and `boot_delay` (a number, whose unit is undocumented).
Each key is optional and the file lists the keys given, one `KEY=value` per
line. That format comes from a wiki page, not from BootMii's source, so check
it on a console.

`usb` takes `rvloader`, which writes `/rvloader/configs/<ID>.cfg` for each game
listed. The ID is the game's code: `RHAP01` for Wii Play, or the four letters of
a WAD's title. Every key is optional and only the keys given are written; the
rest keep RVLoader's default for the game's type. The schema lists the keys.

```yaml
usb:
  rvloader:
    config: { theme: main, wii_load_screen: spinning_disc }
    games:
      RHAP01: { bluetooth: true, usb_saves: false, wifi: auto }
```

`config` writes RVLoader's own `/rvloader/config.cfg`: `theme` names a folder
under `/rvloader/themes` (the theme's files must be on the drive, from a bundle,
or the recipe refuses it), and `wii_load_screen` is `verbose` (the default) or
`spinning_disc`. `saves` puts game saves on the drive, as described under
[Game saves](#game-saves). One of `config`, `games` and `saves` is needed.

Only `sd` takes `bootmii`, and only `usb` takes `rvloader`.

A file from `bootmii` or `rvloader` collides with others like any device file,
so a bundle writing the same path gets the usual warning.

- **`apps`:** each key is the app's folder, `apps/<key>/`.
  - **From an archive:** the archive's one folder holding `boot.dol` or
    `boot.elf` becomes `apps/<key>/`, wherever it sits in the archive
    (`apps/<name>/`, `<name>/`, or the root). An archive with several such
    folders, or with files outside it, needs `folder`.
  - **With `folder`:** a glob naming the one archive folder that becomes
    `apps/<key>/`, such as `folder: "*/wii/gcmm-dark"` for one of GCMM's
    builds. It must match exactly one folder; the rest of the archive is left
    out.
  - **From loose files:** `files` maps each file name to its own source and
    SHA-256.
  - **Either way,** the app must end up with a `boot.dol` or `boot.elf`.
- **`bundles`:** anything else, placed from the root: `unpack: DIR` unpacks the
  whole archive there, `extract` unpacks the files its globs choose, and
  `to: PATH` copies a single file.
- **`extract`:** each key is a glob over the archive's paths (`*`, `**`, `?`,
  `[…]`, `{a,b}`), each value a directory. A matching file loses the folders
  the glob names before its `**` (all of them when it has none) and keeps the
  rest: with `"*/data/**": /data/`, `pkg-1.0/data/x/y` lands at `/data/x/y`.
  Globs match the archive's paths as stored, top folder included: start them
  with `*/` rather than that folder's name, which usually carries the version,
  so a release bump keeps them matching. A glob without `**` matches single
  files only, never a folder. Files no glob matches are left out, as
  RVLoader's bundled BBLoader and old Nintendont are above. A glob matching no
  file, or a file matching two globs, stops the build.
- **Archives:** zips and RAR archives (RAR 1.3 to RAR 7), told apart by their
  contents rather than their name. A RAR archive is unpacked into the download
  directory before its files are placed; encrypted and multi-volume RAR
  archives are refused. macOS `__MACOSX/` and `._*` entries are skipped; other
  entries must be plain files with relative paths.
- **Conflicts:** paths are compared ignoring case, as FAT does. When two entries
  write one path, `--collisions` decides: `overwrite` (the default) keeps the
  later entry, `keep-first` keeps the earlier one, and `error` stops the build
  unless both files are identical. Under `overwrite` and `keep-first`, each file
  that several entries wrote gets one `warning:` line naming the entry that
  won and the ones it displaced or that were ignored. A path used as both a
  file and a directory, or a root `nand.bin` or `keys.bin` on the card, always
  stops the build.
- **Order:** entries are downloaded, extracted and settled in the order they
  appear in the recipe: the `apps` and `bundles` keys in the order you write
  them, and within each one top to bottom. Later entries win under `overwrite`,
  so put a file you want to keep after the one it replaces.

All files are downloaded and checked when the recipe is read, before the NAND
build. Device files are streamed to disk rather than held in memory, so a
multi-gigabyte release works. Each verified download is stored under its
SHA-256: in `WIIFORM_CACHE/files` when that is set, so the next build reuses
it, or in a temporary directory removed with the build otherwise. The one size
limit is FAT32's: a file of 4 GiB or more stops the build, since the card and
USB drive cannot hold it. Open Shop Channel only serves the latest version of each app, so recipes
pin releases on GitHub (or a URL) instead. mega.nz links cannot be downloaded
(their key is in the URL fragment and the file is decrypted in the browser):
mirror the file and use `path`, `inline` or another URL.

Format cards and drives MBR with one FAT32 partition: libfat, which Wii
homebrew uses to read them, does not read GPT partition tables or exFAT.
RVLoader cannot run from the card; it needs its release on a USB drive.

### Game saves

Saves go where the game reads them, each under a key of its own:

```yaml
nand:
  saves: # Wii saves in the NAND, keyed by the six-character disc ID.
    RMCP01: { data_bin: { path: saves/RMCP01/data.bin } }
    RSBE01: { files: { archive: { path: saves/brawl.zip } } }
usb:
  rvloader:
    saves:
      wii: # Wii saves in RVLoader's emulated NAND on the drive.
        RMCP01: { data_bin: { path: saves/RMCP01/data.bin } }
      gc: # GameCube saves, keyed by the four-character game ID.
        GALE: [{ path: saves/GALE-SuperSmashBros.gci }]
```

- **Which Wii key:** RVLoader reads a Wii game's save from the NAND when the
  game's `usb_saves` is off, and from its emulated NAND on the drive
  (`/rvloader/Hiidra/emunand/title/<type>/<game>/data/`) when it is on.
  Neither key implies the other: list the save under the one the game uses, or
  under both.
- **Wii formats:**
  - `data_bin` is the file the Wii Menu's Data Management copies to an SD card
    (`private/wii/title/<ID>/data.bin`), the format save sites share. Its title
    must be the disc ID's, and its files keep the access it records.
  - `files` takes an `archive` (zip or RAR) of the save's files: the folder
    holding `banner.bin` becomes the data folder, and nothing may lie outside
    it. Files get read and write access for everyone.
  - **Title type:** a disc game's title is `00010000-<game>`, or
    `00010004-<game>` for a game with a NAND channel of its own, such as Mario
    Kart Wii. A `data.bin` records which; for `files`, set
    `title_type: game_channel` on those games (the default is `disc`).
  - Names follow the NAND's rule: 1 to 12 printable ASCII characters.
- **In the NAND,** the save is written as IOS writes a disc game's: the title's
  folders, a `uid.sys` entry, and every file owned by the title, in the group
  of the disc's maker (the ID's last two characters). A title whose folder
  already exists is refused.
- **On the drive,** the title gets the folders RVLoader makes for a title it
  creates: `content/` (empty, for the disc's TMD), `data/` and
  `/rvloader/Hiidra/emunand/ticket/<type>/`. RVLoader makes them only when
  `data/` is missing, and without `content/` the game cannot reach its save.
  - When the game has already run from the NAND, RVLoader copies its NAND
    title over the drive's on the first launch with `usb_saves` on, as long as
    the drive's title has no TMD yet. That replaces the drive save with the
    NAND's: list the save under both keys, or start the game from the drive
    first.
- **GameCube:** each game gets the memory card Nintendont reads with RVLoader,
  `/saves/<ID>.raw`, holding the `.gci` files listed for it (Dolphin and most
  save sites export `.gci`). The card is the 59-block card Nintendont makes at
  RVLoader's settings, Shift-JIS for Japanese and Korean games; saves that do
  not fit stop the build.

### Wi-Fi and Wiimotes

`wifi` writes the console's Wi-Fi profile, `/shared2/sys/net/02/config.dat`.
`wifi: keep` copies the profile the seed's console had. `wifi: {set: ...}` writes
the first profile instead:

```yaml
wifi:
  set:
    ssid: HomeNet
    security: wpa2_aes # or open
    passphrase: {file: wifi-passphrase.txt} # or {text: "..."}
```

A passphrase is 8 to 63 printable ASCII characters. A `file` path is relative to
the recipe, and the file's final newline is not part of the passphrase. `open`
takes no passphrase.

`wiimotes: keep` copies the registered Wiimotes (SYSCONF's `BT.DINF`) from the
seed. It needs `setup`, since SYSCONF is written with the system settings.
Whether a copied registration pairs without a re-sync is not yet tested on a
console.

Both `keep` values need a seed made from a console that has that data; the build
stops otherwise.

### cIOS

```yaml
titles:
  cios:
    - d2x:
        github: { repo: wiidev/d2x-cios, tag: d2x-v11-beta3, asset: d2x-v11-beta3.zip }
        sha256: "c2c7c9c5dad247c48f561a2b08f74359227e09271104dec814dbab4ad97e68d3"
      target: { slot: 249, base: 56, revision: 65535, replace_stock_stub: true }
    - path: wads/d2x-250-base57.wad # or a prebuilt cIOS WAD
      sha256: "…"
      target: { slot: 250, base: 57, revision: 65535 }
```

A `cios` entry gives the target slot, base IOS and revision, and either a
prebuilt cIOS WAD (source keys and `sha256`, as for channels) or `d2x`, a d2x
release archive with its own source and `sha256`.

- **Built from `d2x`:** wiiform reads the release's `ciosmaps.xml` and
  modules, downloads the base IOS version the map names from NUS (with the
  cache), applies the map's patches and modules, sets the slot and
  revision, and fakesigns the result. That's what d2x's installer does on the
  console and what WiiPy's `ciosbuild` does on a computer; a d2x v11 beta3
  build matched an independent build byte for byte.
- **Prebuilt:** wiiform checks the WAD's TMD, ticket, decrypted content hashes
  and slot and revision.
- **Either way:** the d2x IOSINFO record must name the requested base.

Slots 248–251 and bases 38, 56, 57, and 58 are supported. An empty slot can be
installed, and an exact installed match is verified and reported. Set
`replace_stock_stub: true` to replace the verified Nintendo v65280 stub in
slot 249 or 250. Other occupied slots only accept an exact match, and an `ios`
and a `cios` cannot share a slot.

```sh
wii-nand install-cios INPUT_NAND OUTPUT_NAND FILE --sha256 HEX [--d2x] \
  --slot 249 --base 56 --revision 65535 --replace-stock-stub
```

`FILE` is a WAD path or HTTPS URL, or with `--d2x` the d2x release to build
from (the cache settings apply).

### Seed input

The seed contains plaintext console key material. Save the output privately.
Builds accept seeds from EUR, USA and JPN consoles only. Other `AREA` values,
such as AUS or KOR, are rejected.
A footer-bearing backup supplies its own keys. For a footerless backup, pass
its matching 1,024-byte sidecar explicitly.

```sh
(umask 077; wii-seed BACKUP > console.seed.yaml)
(umask 077; wii-seed FOOTERLESS_BACKUP --keys keys.bin > console.seed.yaml)
```

The key footer is stored as three groups, each with its own SHA-256: `console`
(identifiers, fixed for a console), `counters` (they move with use) and `secret`
(key material, fixed). Comparing two seeds of one console therefore shows what
changed. The text header is not stored; each build writes a BackupMii header.
When the console has them, the seed also keeps its Wi-Fi profile (`wifi`) and
registered Wiimotes (`wiimotes`). A console that never had one holds zeros
there, and the seed leaves the key out. Each is written as plain text (the network
name, passphrase and addresses) when that text rebuilds the stored file exactly,
and as bytes otherwise. Either way a SHA-256 is kept, so an edited field is
refused rather than built; change a Wi-Fi profile with `wifi: {set: ...}`.

Use `--seed -` to pipe plaintext YAML directly into the builder.

```sh
wii-seed BACKUP | wiiform --seed - --recipe recipe.yaml --output prepared-console
```

`--recipe -` reads the recipe from stdin instead, for a recipe another tool
produces, such as one assembled with `yq`. WAD paths in it are then relative to
the working directory. Only one of the two can be `-`, but either can also be a
pipe: with process substitution an encrypted seed never touches the disk.

```sh
cat wads.yaml recipe.yaml | yq 'explode(.) | del(."x-WAD")' \
  | wiiform --seed <(age -d console.seed.yaml.age) --recipe - --output prepared-console
```

Seeds from an earlier layout are rejected and need regenerating from their
backups. See the [seed format](docs/migration.md#what-a-seed-contributes).

## Direct commands

```sh
wii-nand install-title INPUT OUTPUT TITLE_ID VERSION
wii-nand install-wad INPUT OUTPUT PACKAGE.wad --sha256 SHA256
wii-nand install-wad INPUT OUTPUT 'https://example.com/package.wad' --sha256 SHA256
wii-nand remove-title INPUT OUTPUT TITLE_ID
wii-nand install-priiloader INPUT OUTPUT --hack fix_480p --hack block_disc_updates
```

`wii-nand install-title` uses the same `WIIFORM_CACHE` and
`WIIFORM_NUS_OFFLINE` environment variables as `wiiform`.

Each edit requires a new output path. Run `wii-nand <command> --help` for
settings and Priiloader options. `install-wad` takes `--allow-unsigned` for a
community channel. The Priiloader edit uses the pinned defaults. Pass a switch
such as `--stop-disc` or `--white-background` to enable it, and `--hack NAME`
once per hack.
An edit uses about 528 MiB of memory for the working NAND plus the payload.

## Container images

Wiiform is released as container images, one per command. `mise run image`
(`docker buildx bake`) builds all three; with podman, build one target at a
time.

```sh
podman build --target wiiform -t wiiform .
podman build --target wii-seed -t wii-seed .
podman build --target wii-nand -t wii-nand .
```

Set `--build-arg BUILD_JOBS=N` to match the memory of the build host; the
default of 2 fits a 2 GiB machine. The images run as an unprivileged user, so
mount an output directory that user can write to.

```sh
podman run --rm -v "$PWD/backups:/in:ro" wii-seed /in/nand.bin |
    podman run --rm -i -v "$PWD/work:/work" wiiform \
        --seed - --recipe /work/recipe.yaml --output /work/bundle
```

CI builds the images for amd64 and arm64 and publishes them to the GitHub
container registry from `main` and from release tags. Publishing waits for the
tests to pass on the same commit.

- `main` publishes `ghcr.io/vic1707/<image>:main`.
- A release tag `vX.Y.Z` publishes `:vX.Y.Z` and `:latest`. The tag must match
  `version` in `wiiform-cli/Cargo.toml`, because the images report that version
  with `--version`; CI refuses the tag otherwise.

## License and attribution

Wiiform is distributed under the GNU GPL, version 3 or (at your option) any
later version (GPL-3.0-or-later), see [`LICENSE`](LICENSE). The commands link
WiiQt, which is GPL-3.0-only, so the built commands and images are under
GPLv3. [`THIRD_PARTY.md`](THIRD_PARTY.md) records every component and its
license. Each image carries the license notices of what it contains under
`/usr/share/licenses/wiiform` and `/usr/share/doc`, with `SOURCE.txt`
saying where to get the source.
