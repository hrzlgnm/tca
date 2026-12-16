#!/usr/bin/env python3
# Copyright 2026 hrzlgnm
# SPDX-License-Identifier: MIT

from pathlib import Path
import subprocess
import struct
import tempfile


ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "src-tauri" / "icons"
SVG = ICONS / "icon.svg"


def render(size: int, output: Path) -> None:
    subprocess.run(
        [
            "magick",
            "-background",
            "none",
            str(SVG),
            "-resize",
            f"{size}x{size}",
            "-define",
            "png:color-type=6",
            str(output),
        ],
        check=True,
    )


def write_icns(output: Path, sizes: tuple[tuple[int, str], ...]) -> None:
    with tempfile.TemporaryDirectory() as directory:
        entries = []
        for size, type_code in sizes:
            png = Path(directory) / f"{size}.png"
            render(size, png)
            data = png.read_bytes()
            entries.append(type_code.encode("ascii") + struct.pack(">I", len(data) + 8) + data)
        body = b"".join(entries)
        output.write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


def main() -> None:
    for size, name in ((32, "32x32.png"), (64, "64x64.png"), (128, "128x128.png"), (256, "128x128@2x.png"), (512, "icon.png")):
        render(size, ICONS / name)

    subprocess.run(
        [
            "magick",
            "-background",
            "none",
            str(SVG),
            "-define",
            "icon:auto-resize=16,32,48,64,128,256",
            str(ICONS / "icon.ico"),
        ],
        check=True,
    )
    write_icns(
        ICONS / "icon.icns",
        ((16, "icp4"), (32, "icp5"), (48, "icp6"), (128, "ic07"), (256, "ic08"), (512, "ic09")),
    )


if __name__ == "__main__":
    main()
