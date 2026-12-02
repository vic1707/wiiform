#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Puts the license notices and source pointers of everything a container image
# ships into ROOTFS/usr/share/licenses/wiiform and ROOTFS/usr/share/doc.
#
#     tools/image-notices.sh ROOTFS
#
# Runs in the Containerfile's Debian builder, after `mise run build` and
# `mise run licenses` and after the shared libraries are copied into ROOTFS:
# every file under ROOTFS that came from a Debian package gets that package's
# copyright file. WIIFORM_REVISION names the commit the image is built from.
set -euo pipefail

rootfs=${1:?usage: tools/image-notices.sh ROOTFS}
notices=$rootfs/usr/share/licenses/wiiform
mkdir -p "$notices"

# Wiiform, and what is compiled into the commands.
cp LICENSE THIRD_PARTY.md "$notices/"
cp build/licenses/rust-crates.txt "$notices/"
cp -R build/licenses/wiiqt-nand "$notices/wiiqt-nand"
mkdir -p "$notices/priiloader"
cp wiiform-cli/assets/priiloader/LICENSE "$notices/priiloader/LICENSE"

# The Debian packages the copied files belong to. ca-certificates.crt is
# generated, so no package owns it: name its package directly.
packages=(ca-certificates)
while IFS= read -r file; do
    path=/${file#"$rootfs"/}
    for candidate in "$path" "$(realpath "$path")"; do
        # dpkg-query also reports diversions ("diversion by libc6 from: ..."),
        # which name no owner.
        if owner=$(dpkg-query -S "$candidate" 2>/dev/null | grep -v '^diversion by' | head -n 1) \
            && [ -n "$owner" ]; then
            packages+=("${owner%%: *}")
            break
        fi
    done
done < <(find "$rootfs" -type f ! -path "$rootfs/tmp/*" ! -path "$rootfs/usr/share/*")
mapfile -t packages < <(printf '%s\n' "${packages[@]}" | tr ',' '\n' | sed 's/^ *//; s/:.*//' | sort -u)

for package in "${packages[@]}"; do
    mkdir -p "$rootfs/usr/share/doc/$package"
    cp -L "/usr/share/doc/$package/copyright" "$rootfs/usr/share/doc/$package/copyright"
done
# Debian's copyright files refer to the full texts here.
mkdir -p "$rootfs/usr/share"
cp -RL /usr/share/common-licenses "$rootfs/usr/share/common-licenses"

dpkg-query -W -f='${binary:Package}\t${Version}\t${source:Package}\t${source:Version}\n' "${packages[@]}" \
    > "$notices/debian-packages.txt"

wiiqt=$(sed -n 's/.*add_versions("\([^"]*\)", "\([0-9a-f]*\)").*/\1 (commit \2)/p' xmake/wiiqt-nand.lua)
priiloader=$(sed -n 's/^VERSION = "\(.*\)"$/\1/p' tools/priiloader-extract.py)
cat > "$notices/SOURCE.txt" <<EOF
Where to get the source of what this image contains
=====================================================

wiiform, wii-seed, wii-nand and libwiiform-core.so are built from

  https://github.com/vic1707/wiiform
  commit ${WIIFORM_REVISION:-unknown}

with the build scripts in that repository (Containerfile, xmake.lua, Cargo.lock).
They link:

- WiiQt's NAND library, wiiqt-tools ${wiiqt}
  https://github.com/vic1707/wiiqt-tools
- The Rust crates listed in rust-crates.txt, at the versions Cargo.lock pins,
  from https://crates.io

The commands carry Priiloader ${priiloader}'s NAND app and hack definitions,
unmodified: https://github.com/DacoTaco/priiloader/releases/tag/${priiloader}
(source at that tag; tools/priiloader-extract.py shows how they are taken from
the release).

The shared libraries and CA certificates come from the Debian packages listed
in debian-packages.txt (binary package, version, source package, source
version). Their source is at https://snapshot.debian.org/package/<source>/<version>/
and their copyright files are under /usr/share/doc.
EOF
