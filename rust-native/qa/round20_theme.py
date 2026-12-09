"""Apply a dark theme and capture the shell to check the recolored decorations.

The coverage masks are color independent, so this verifies the palette swap
reaches the borders, icons and row highlights rather than the shape cache.

Usage:
    python round20_theme.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
import json
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, spawn
from smoke import USER32, matching_window, wait_until

USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.SetForegroundWindow.argtypes = (w.HWND,)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.UpdateWindow.argtypes = (w.HWND,)
USER32.UpdateWindow.restype = w.BOOL

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
APPEARANCE = "WimdAppearance"
DARK = 452


def records(path):
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1] if line]


def grab(window, destination, box=None, scale=1):
    assert capture(window, destination), destination
    outer = w.RECT()
    inner = w.RECT()
    USER32.GetWindowRect(window, ct.byref(outer))
    USER32.GetClientRect(window, ct.byref(inner))
    border = (outer.right - outer.left - inner.right) // 2
    caption = outer.bottom - outer.top - inner.bottom - border
    with Image.open(destination) as image:
        result = image.convert("RGB").crop(
            (border, caption, border + inner.right, caption + inner.bottom)
        )
        if box:
            result = result.crop(box)
        if scale != 1:
            result = result.resize(
                (result.width * scale, result.height * scale), Image.NEAREST
            )
        result.save(destination)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "theme")
    try:
        USER32.SetForegroundWindow(host)
        wait_until(
            lambda: next(
                (row for row in records(log) if row["stage"] == "preview_first_draw"),
                None,
            ),
            child,
        )
        command(host, 129)
        settings = wait_until(
            lambda: (
                window
                if (window := matching_window(child.pid, APPEARANCE))
                and USER32.IsWindowVisible(window)
                else None
            ),
            child,
        )
        before = len([r for r in records(log) if r["stage"] == "appearance_applied"])
        command(settings, DARK)
        command(settings, 407)
        wait_until(
            lambda: len([r for r in records(log) if r["stage"] == "appearance_applied"]) > before,
            child,
        )
        command(settings, 1)
        wait_until(lambda: not matching_window(child.pid, APPEARANCE), child)
        USER32.SetForegroundWindow(host)
        USER32.UpdateWindow(host)
        grab(host, output / "dark.png", (0, 0, 1100, 300), 2)
        grab(host, output / "dark-toolbar.png", (0, 0, 1100, 60), 4)
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
