#!/usr/bin/env python3
# Copyright 2026 hrzlgnm
# SPDX-License-Identifier: MIT

from pathlib import Path
import re
import struct
import subprocess
import sys
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "src-tauri" / "icons"
SVG = ICONS / "icon.svg"
PNG_SIZES = {
    "32x32.png": 32,
    "64x64.png": 64,
    "128x128.png": 128,
    "128x128@2x.png": 256,
    "icon.png": 512,
}


def identify(path: Path) -> str:
    return subprocess.run(
        ["magick", "identify", "-format", "%m %wx%h %[channels]", str(path)],
        check=True,
        capture_output=True,
        text=True,
    ).stdout


def check_icns(path: Path) -> None:
    data = path.read_bytes()
    if data[:4] != b"icns" or struct.unpack(">I", data[4:8])[0] != len(data):
        raise AssertionError(f"{path.name} is not a valid ICNS container")
    expected_types = {b"icp4", b"icp5", b"icp6", b"ic07", b"ic08", b"ic09"}
    found_types = set()
    offset = 8
    while offset < len(data):
        type_code = data[offset : offset + 4]
        length = struct.unpack(">I", data[offset + 4 : offset + 8])[0]
        if length < 8 or offset + length > len(data):
            raise AssertionError(f"{path.name} contains a malformed entry")
        found_types.add(type_code)
        offset += length
    if found_types != expected_types:
        raise AssertionError(f"{path.name} has unexpected resolutions")


def main() -> int:
    root = ET.parse(SVG).getroot()
    if root.tag != "{http://www.w3.org/2000/svg}svg":
        raise AssertionError("icon.svg is not an SVG document")
    source = SVG.read_text()
    if re.search(r"<(script|image)\b|(?:href|url)\s*=", source, re.IGNORECASE):
        raise AssertionError("icon.svg contains a forbidden external or executable reference")
    if "viewBox" not in root.attrib:
        raise AssertionError("icon.svg has no viewBox")

    for name, size in PNG_SIZES.items():
        path = ICONS / name
        if not path.exists():
            raise AssertionError(f"missing {path}")
        result = identify(path)
        if f"{size}x{size}" not in result:
            raise AssertionError(f"{name} has unexpected dimensions: {result}")
        if "a" not in result:
            raise AssertionError(f"{name} has no alpha channel")

    ico = ICONS / "icon.ico"
    if not ico.exists():
        raise AssertionError(f"missing {ico}")
    ico_header = ico.read_bytes()
    if ico_header[:4] != b"\x00\x00\x01\x00" or int.from_bytes(ico_header[4:6], "little") != 6:
        raise AssertionError("icon.ico does not contain six images")

    icns = ICONS / "icon.icns"
    if not icns.exists():
        raise AssertionError(f"missing {icns}")
    check_icns(icns)

    readme = (ROOT / "README.md").read_text()
    if not re.search(
        r'<img src="src-tauri/icons/icon\.svg" alt="calendar-and-clock icon" width="64">',
        readme,
    ):
        raise AssertionError("README does not reference the canonical SVG with alt text")

    print("icon assets are valid")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (AssertionError, ET.ParseError, subprocess.CalledProcessError) as error:
        print(f"icon check failed: {error}", file=sys.stderr)
        raise SystemExit(1)
