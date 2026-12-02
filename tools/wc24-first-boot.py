#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Make wiiform-cli/assets/wc24/first-boot.zip from a console's NAND dump.

The Wii Menu creates /shared2/wc24 the first time a console starts. Games that
use WiiConnect24, such as Mario Kart Wii, cannot save without it, so wiiform
writes the same files into every NAND it builds. This tool takes them from a
BootMii dump of a console that has booted the Wii Menu once, removes what is
specific to that console, checks the result and writes the zip wiiform embeds.

Run it with the standard library only; it reads the dump and writes nothing but
the zip:

    tools/wc24-first-boot.py nand.bin keys.bin wiiform-cli/assets/wc24/first-boot.zip

The dump is only read. Never commit a dump or the files taken from it as they
are: only this tool's output.
"""

from __future__ import annotations

import argparse
import hashlib
import struct
import sys
import zipfile
from pathlib import Path

# --- AES-128 decryption, enough for the NAND's clusters ---------------------


def _times(a: int, b: int) -> int:
    """Multiplication in GF(2^8) modulo the AES polynomial."""
    result = 0
    while b:
        if b & 1:
            result ^= a
        a = ((a << 1) ^ 0x11B) if a & 0x80 else a << 1
        b >>= 1
    return result


def _sbox() -> list[int]:
    inverse = [0] * 256
    for a in range(1, 256):
        inverse[a] = next(b for b in range(1, 256) if _times(a, b) == 1)
    box = []
    for a in range(256):
        b = inverse[a]
        rotations = b
        for shift in range(1, 5):
            rotations ^= ((b << shift) | (b >> (8 - shift))) & 0xFF
        box.append(rotations ^ 0x63)
    return box


SBOX = _sbox()
INVERSE_SBOX = [SBOX.index(value) for value in range(256)]
MIX = {factor: [_times(value, factor) for value in range(256)] for factor in (9, 11, 13, 14)}


def _round_keys(key: bytes) -> list[list[int]]:
    words = [list(key[i:i + 4]) for i in range(0, 16, 4)]
    constant = 1
    for i in range(4, 44):
        word = list(words[i - 1])
        if i % 4 == 0:
            word = [SBOX[b] for b in word[1:] + word[:1]]
            word[0] ^= constant
            constant = _times(constant, 2)
        words.append([a ^ b for a, b in zip(words[i - 4], word)])
    return [sum(words[r * 4:r * 4 + 4], []) for r in range(11)]


def _decrypt_block(keys: list[list[int]], block: bytes) -> list[int]:
    state = [b ^ k for b, k in zip(block, keys[10])]
    for round_ in range(9, -1, -1):
        state = [state[(i - 4 * (i % 4)) % 16] for i in range(16)]  # inverse ShiftRows
        state = [INVERSE_SBOX[b] ^ k for b, k in zip(state, keys[round_])]
        if round_:
            mixed = []
            for c in range(0, 16, 4):
                a = state[c:c + 4]
                for row in range(4):
                    # Row r of InvMixColumns: the factors 14, 11, 13, 9 rotated right by r.
                    f = [14, 11, 13, 9][4 - row:] + [14, 11, 13, 9][:4 - row]
                    mixed.append(MIX[f[0]][a[0]] ^ MIX[f[1]][a[1]] ^ MIX[f[2]][a[2]] ^ MIX[f[3]][a[3]])
            state = mixed
    return state


def decrypt_cbc(keys: list[list[int]], data: bytes) -> bytes:
    """A NAND cluster: AES-128-CBC with a zero IV."""
    out = bytearray()
    previous = bytes(16)
    for i in range(0, len(data), 16):
        block = data[i:i + 16]
        out += bytes(a ^ b for a, b in zip(_decrypt_block(keys, block), previous))
        previous = block
    return bytes(out)


# --- The NAND's file system (SFFS) ------------------------------------------

PAGE_WITH_SPARE = 0x840
PAGE = 0x800
NAND_SIZE = 0x21000000
NAND_KEY = slice(0x158, 0x168)  # in a BootMii key footer


class Nand:
    def __init__(self, image: Path, footer: bytes):
        self.file = image.open("rb")
        self.keys = _round_keys(footer[NAND_KEY])
        newest = max(
            (struct.unpack(">I", head[4:8])[0], cluster)
            for cluster in range(0x7F00, 0x8000, 16)
            if (head := self._raw(cluster)[:8])[:4] == b"SFFS"
        )
        block = b"".join(self._raw(newest[1] + i) for i in range(16))
        self.fat = struct.unpack(">32768H", block[0xC:0x1000C])
        self.fst = block[0x1000C:]
        self.entries: dict[str, dict] = {}
        self._walk(self._entry(0)["sub"], "")

    def _raw(self, cluster: int) -> bytes:
        out = b""
        for page in range(cluster * 8, cluster * 8 + 8):
            self.file.seek(page * PAGE_WITH_SPARE)
            out += self.file.read(PAGE)
        return out

    def _entry(self, index: int) -> dict:
        raw = self.fst[index * 0x20:(index + 1) * 0x20]
        mode, attr, sub, sibling, size, uid, gid, _ = struct.unpack(">BBHHIIHI", raw[12:])
        return {
            "name": raw[:12].split(b"\0")[0].decode("ascii"),
            "directory": mode & 3 == 2,
            "access": ((mode >> 6) & 3, (mode >> 4) & 3, (mode >> 2) & 3),
            "attr": attr, "sub": sub, "sibling": sibling, "size": size, "uid": uid, "gid": gid,
        }

    def _walk(self, index: int, parent: str) -> None:
        while index != 0xFFFF:
            entry = self._entry(index)
            path = f"{parent}/{entry['name']}"
            self.entries[path] = entry
            if entry["directory"]:
                self._walk(entry["sub"], path)
            index = entry["sibling"]

    def read(self, path: str) -> bytes:
        entry = self.entries[path]
        out = bytearray()
        cluster = entry["sub"]
        while len(out) < entry["size"]:
            if cluster >= 0xFFF0:
                sys.exit(f"{path} ends before its size")
            out += decrypt_cbc(self.keys, self._raw(cluster))
            cluster = self.fat[cluster]
        return bytes(out[:entry["size"]])


# --- The files and how they are cleaned --------------------------------------

ROOT = "/shared2/wc24"
SYSTEM_MENU = (0x1000, 1)
KD = (12, 12)
# Every entry the Wii Menu creates under ROOT, with its owner and size; wiiform-cli/src/first_boot.rs
# lists the same.
FILES = {
    "nwc24msg.cfg": (SYSTEM_MENU, 0x400),
    "nwc24msg.cbk": (SYSTEM_MENU, 0x400),
    "nwc24fl.bin": (SYSTEM_MENU, 0x8060),
    "nwc24fls.bin": (SYSTEM_MENU, 0x3200),
    "nwc24dl.bin": (SYSTEM_MENU, 0xF800),
    "misc.bin": (KD, 0x400),
    "mbox/wc24send.ctl": (SYSTEM_MENU, 0x4000),
    "mbox/wc24recv.ctl": (SYSTEM_MENU, 0x8000),
    "mbox/wc24send.mbx": (SYSTEM_MENU, 0x200000),
    "mbox/wc24recv.mbx": (SYSTEM_MENU, 0x700000),
}
DIRECTORIES = {"": SYSTEM_MENU, "mbox": SYSTEM_MENU}
# Dolphin's Data/Sys/Wii/shared2/wc24 (commit c3eec379df65), factory-clean files.
DOLPHIN_SHA256 = {
    "nwc24fl.bin": "ed94af416c47ed3bc2c944ebcd1d734b8935d9697feb0f7039d8fea3ec514c18",
    "nwc24fls.bin": "c3a4a5649d6ed2322a0de98d2258b96a6a1d3c0179854fd21e9835d529736822",
    "mbox/wc24send.ctl": "430c3795f1a0aeb198bf626a4a2ff6d123321d453807dd7b904dc3b74db35d13",
    "mbox/wc24recv.ctl": "efa39268e7071941e4fe429d49c86d73bee952df95d91d7909c478dd1bc9050a",
}


def config_checksum(config: bytes) -> int:
    return sum(struct.unpack(">255I", config[:0x3FC])) & 0xFFFFFFFF


def clean_config(config: bytearray) -> bytes:
    """nwc24msg.cfg as it is before the console has a Wii number: the number (0x08),
    its generation count (0x10) and the creation stage (0x14) at zero, and no
    server password (0x58) or mail check ID (0x78)."""
    if config[:4] != b"WcCf" or config_checksum(config) != struct.unpack(">I", config[0x3FC:])[0]:
        sys.exit("nwc24msg.cfg is not a valid WiiConnect24 configuration")
    for start, end in ((0x08, 0x18), (0x58, 0x9C)):
        config[start:end] = bytes(end - start)
    if struct.unpack(">I", config[0x3F8:0x3FC])[0] != 0:
        sys.exit("nwc24msg.cfg enables WiiConnect24 booting; expected a console without it")
    config[0x3FC:] = struct.pack(">I", config_checksum(config))
    return bytes(config)


def clean_downloads(downloads: bytearray) -> bytes:
    """nwc24dl.bin without the tasks the Wii Menu registered: the header stays,
    the 120 records are zero and each slot holds only its index and 0xff."""
    if downloads[:4] != b"WcDl" or struct.unpack(">IIIHHH", downloads[4:22]) != (1, 0, 0, 32, 8, 120):
        sys.exit("nwc24dl.bin does not have the expected header")
    downloads[0x80:0x800] = bytes(0x780)
    for slot in range(120):
        start = 0x800 + slot * 0x200
        downloads[start:start + 0x200] = struct.pack(">HB", slot, 0xFF) + bytes(0x1FD)
    if any(downloads[0x800 + 120 * 0x200:]):
        sys.exit("nwc24dl.bin has data after its slots")
    return bytes(downloads)


def cleaned(nand: Nand) -> dict[str, bytes]:
    expected = {f"{ROOT}/{name}".rstrip("/") for name in [*FILES, *DIRECTORIES]}
    found = {path for path in nand.entries if path == ROOT or path.startswith(ROOT + "/")}
    if found != expected:
        sys.exit(f"{ROOT} differs from the expected tree: {sorted(found ^ expected)}")
    for name, owner in DIRECTORIES.items():
        entry = nand.entries[f"{ROOT}/{name}".rstrip("/")]
        if not entry["directory"] or (entry["uid"], entry["gid"]) != owner:
            sys.exit(f"{ROOT}/{name}: unexpected kind or owner")
    files = {}
    for name, (owner, size) in FILES.items():
        entry = nand.entries[f"{ROOT}/{name}"]
        if entry["directory"] or (entry["uid"], entry["gid"]) != owner or entry["size"] != size:
            sys.exit(f"{ROOT}/{name}: unexpected kind, owner or size")
        if entry["access"] != (3, 3, 3) or entry["attr"] != 0:
            sys.exit(f"{ROOT}/{name}: unexpected access or attributes")
        files[name] = nand.read(f"{ROOT}/{name}")

    for name, digest in DOLPHIN_SHA256.items():
        if hashlib.sha256(files[name]).hexdigest() != digest:
            sys.exit(f"{name} is not the factory file")
    for name in ("mbox/wc24send.ctl", "mbox/wc24recv.ctl"):
        if struct.unpack(">I", files[name][8:12])[0] != 0:
            sys.exit(f"{name} lists mail")
    files["nwc24msg.cfg"] = clean_config(bytearray(files["nwc24msg.cfg"]))
    files["nwc24msg.cbk"] = files["nwc24msg.cfg"]
    files["nwc24dl.bin"] = clean_downloads(bytearray(files["nwc24dl.bin"]))
    return files


def write_zip(files: dict[str, bytes], output: Path) -> None:
    """Deterministic: fixed order, date and permissions."""
    with zipfile.ZipFile(output, "w") as archive:
        for name in FILES:
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, files[name], compresslevel=9)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("nand", type=Path, help="BootMii NAND dump, with or without its key footer")
    parser.add_argument("keys", type=Path, nargs="?", help="keys.bin, when the dump has no footer")
    parser.add_argument("output", type=Path, help="zip to write")
    arguments = parser.parse_args()
    size = arguments.nand.stat().st_size
    if arguments.keys:
        footer = arguments.keys.read_bytes()
    elif size == NAND_SIZE + 0x400:
        with arguments.nand.open("rb") as image:
            image.seek(NAND_SIZE)
            footer = image.read()
    else:
        sys.exit("the dump has no key footer: give keys.bin")
    if size not in (NAND_SIZE, NAND_SIZE + 0x400) or len(footer) != 0x400:
        sys.exit("expected a BootMii NAND dump and its 1024-byte keys")
    write_zip(cleaned(Nand(arguments.nand, footer)), arguments.output)


if __name__ == "__main__":
    main()
