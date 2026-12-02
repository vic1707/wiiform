# Third-party components and attribution

Wiiform's project license is GPL-2.0-only. Migrated source retains original
copyright and SPDX headers. The final source and binary release must include
the applicable upstream license notices and corresponding license texts.

| Component | Use | Source / pin | License handling |
| --- | --- | --- | --- |
| WiiQt NAND tools | NAND filesystem, title and console-format operations | [vic1707/wiiqt-tools](https://github.com/vic1707/wiiqt-tools), commit pinned in [xmake/wiiqt-nand.lua](xmake/wiiqt-nand.lua) | GPL-2.0-only; preserve its `COPYING` and notices in source/release bundles |
| Priiloader | Wii-side installer app and hack definitions, and the source reference for the host-side installation | [DacoTaco/priiloader](https://github.com/DacoTaco/priiloader) 0.10.0, commit `2b70b3693e9dc3e144db1a73224921d405081663`; `priiloader.app` (SHA-256 `f4508801cc4274bbcb74c07551d591486209c634fbf44f65765685fb19ec0157`) and `hacks_hash.ini` (SHA-256 `aea1a0009a327298f0608809c240aaf0ca5f5de3b12ef7ad761901dc4cb74ff4`) are redistributed unmodified under `wiiform-cli/assets/priiloader/` and compiled into the commands. `tools/priiloader-extract.py` reproduces them from the release's `Priiloader_v0_10.zip` (SHA-256 `312881836bc62ae55d496a9caef987d19493f635e26079bc60ecde08a2a31c1d`): the app is cut from the installer that carries it, the definitions and `LICENSE` are taken from the zip | GPL-2.0; its `LICENSE` is committed beside the files; Wiiform host integration remains separately identified as project code |
| d2x cIOS | Modules and `ciosmaps.xml` a `titles.cios` entry builds from | [wiidev/d2x-cios](https://github.com/wiidev/d2x-cios) release the recipe names, checked against its SHA-256; how a map is applied follows [WiiPy](https://github.com/NinjaCheetah/WiiPy)'s `ciosbuild` (MIT) | Downloaded at build time into the user's NAND image, not redistributed |
| RVLoader | Bootloader stored as Priiloader's boot file and Wi-Fi driver module for the derived IOS, when a recipe asks for `rvloader`; reference for how the installer derives its IOS | [Aurelio92/RVLoader](https://github.com/Aurelio92/RVLoader) or a fork: the release archive the recipe names, checked against its SHA-256; the bootloader is taken from the installer (`apps/RVLoader/installer.dol`) and the Wi-Fi driver from `rvloader/Hiidra/modules/wd.bin`. `wiiform-lib/src/nand/RvloaderIos.cpp` reproduces the installer's module layout and byte patches | GPL-3.0; the release is downloaded at build time and the two files go into the user's NAND image; nothing is redistributed in Wiiform's source or binaries |
| WiiConnect24 first-boot files | The `/shared2/wc24` files the Wii Menu creates on a console's first start, written into every image | Taken from a console's NAND after its first start by `tools/wc24-first-boot.py`, with the console-specific values (Wii number, server password, download tasks) cleared; `nwc24fl.bin`, `nwc24fls.bin` and the two `.ctl` files equal [Dolphin](https://github.com/dolphin-emu/dolphin)'s `Data/Sys/Wii/shared2/wc24` copies. Embedded as `wiiform-cli/assets/wc24/first-boot.zip` | Factory-state Wii system data created by Nintendo's system software |
| Qt | Native runtime: the Core and Network libraries used by WiiQt | Host Qt SDK during build; exact detected SDK recorded by xmake package configuration | Follow the license notices shipped with the Qt distribution and include applicable notices with binary releases |
| Rust crates | CLI (clap, clap-stdin), parsing, schema, hashing, XZ compression, Wii save decryption (aes, cbc, md-5), zip reading (zip with zlib-rs), RAR reading (rars) and glob matching (globset) for SD and USB files, XML reading (roxmltree) for d2x maps, CXX bridge and reqwest HTTPS with Rustls/AWS-LC | Exact resolved graph in `Cargo.lock` | Preserve each crate's license metadata/notices; generate a complete notice list before publishing binaries |

The `aws-lc-sys` crate declares Apache-2.0 among its required licenses, and
the `rars` crate is Apache-2.0 only. Their use in the GPL-2.0-only binary needs
review before public distribution. RARLAB's own UnRAR code is not used: its
license is incompatible with the GPL.
[Apache Software Foundation compatibility notes](https://www.apache.org/licenses/GPL-compatibility)

## Build tools and packaging tools

Xmake, CMake, the Rust toolchain/Cargo, and platform compiler/build utilities
are development tools rather than Wiiform runtime features. They are pinned
where practical in `.mise.toml`; Qt and the platform C++ toolchain currently
need independent host provisioning. The container images take the Qt runtime
from Debian packages, which carry their own notices.

## Distribution checklist

Before a public release:

- Include Wiiform's GPL-2.0-only `LICENSE` and preserve all source notices.
- Include WiiQt and Priiloader upstream license texts and attribution.
- Generate a complete license/notice inventory for the locked Rust graph,
  and the shipped Qt runtime.
- Verify that the container images contain every required runtime license
  notice.
- Publish corresponding source and build/packaging scripts with each binary
  release, consistent with the applicable licenses.

This inventory is a migration-stage record, not a legal determination. The
final release packaging review must verify exact upstream license files and
Qt distribution obligations for the selected SDK/runtime.
