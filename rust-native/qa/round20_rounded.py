"""Capture the pilot controls for the rounded-corner and icon work.

Crops the toolbar, the selected sidebar row and the appearance cards out of a
real window, then writes 4x nearest-neighbour enlargements so corner coverage
and icon edges can be inspected pixel by pixel.

Usage:
    python round20_rounded.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, spawn
from smoke import USER32, matching_window, wait_until

USER32.GetDpiForWindow.argtypes = (w.HWND,)
USER32.GetDpiForWindow.restype = w.UINT
USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.SetForegroundWindow.argtypes = (w.HWND,)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)

APPEARANCE = "WimdAppearance"
FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"


def frame(window):
    """Returns (left, top, width, height) of the client area in window pixels."""
    outer = w.RECT()
    inner = w.RECT()
    assert USER32.GetWindowRect(window, ct.byref(outer))
    assert USER32.GetClientRect(window, ct.byref(inner))
    border = (outer.right - outer.left - inner.right) // 2
    caption = outer.bottom - outer.top - inner.bottom - border
    return border, caption, inner.right, inner.bottom


def grab(window, destination):
    """Captures once and returns the client-area image."""
    assert capture(window, destination), destination
    left, top, width, height = frame(window)
    with Image.open(destination) as image:
        return image.convert("RGB").crop((left, top, left + width, top + height))


def save(image, destination, box=None, scale=1):
    result = image.crop(box) if box else image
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

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "rounded")
    settings = None
    try:
        USER32.SetForegroundWindow(host)
        wait_until(
            lambda: next(
                (
                    row
                    for row in _rows(log)
                    if row["stage"] == "preview_first_draw"
                ),
                None,
            ),
            child,
        )
        dpi = USER32.GetDpiForWindow(host)
        px = lambda value: value * dpi // 96
        print(f"dpi={dpi}")

        shot = grab(host, output / "window.png")
        save(shot, output / "toolbar-4x.png", (0, 0, shot.width, px(46)), 4)
        save(shot, output / "sidebar-4x.png", (0, px(44), px(300), px(260)), 4)

        # Appearance page: theme cards and numeric field frames.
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
        USER32.SetForegroundWindow(settings)
        shot = grab(settings, output / "appearance.png")
        save(shot, output / "cards-4x.png", (px(8), px(36), px(430), px(300)), 4)

        # Font page: numeric combo frames and the buffered sample cards.
        command(settings, 431)
        shot = grab(settings, output / "fonts.png")
        save(shot, output / "fonts-4x.png", (px(8), px(36), shot.width, shot.height), 2)
    finally:
        if settings:
            USER32.PostMessageW(settings, 0x0010, 0, 0)
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


def _rows(path):
    import json

    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1] if line]


if __name__ == "__main__":
    main()
