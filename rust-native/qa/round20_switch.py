"""Switch sidebar tabs and verify the toolbar band is not re-laid out.

Reads the `sidebar_switch_layout` records the app writes for every switch and
captures each resulting page, so a stale or half-painted sidebar is visible.

Usage:
    python round20_switch.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
import json
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, spawn
from smoke import USER32, wait_until

USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.SetForegroundWindow.argtypes = (w.HWND,)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.UpdateWindow.argtypes = (w.HWND,)
USER32.UpdateWindow.restype = w.BOOL

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
TABS = [("workspace", 150), ("recent", 151), ("outline", 152)]


def records(path):
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1] if line]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "switch")
    try:
        USER32.SetForegroundWindow(host)
        seen = 0
        for name, command_id in TABS:
            command(host, command_id)
            wait_until(
                lambda: len([r for r in records(log) if r["stage"] == "sidebar_switch_layout"]) > seen,
                child,
            )
            seen += 1
            USER32.UpdateWindow(host)
            assert capture(host, output / f"{name}.png"), name
            with Image.open(output / f"{name}.png") as image:
                image.convert("RGB").crop((0, 44, 300, 300)).resize(
                    (300 * 3, 256 * 3), Image.NEAREST
                ).save(output / f"{name}-3x.png")
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)

    rows = [r for r in records(log) if r["stage"] == "sidebar_switch_layout"]
    for row in rows:
        print(row["details"])


if __name__ == "__main__":
    main()
