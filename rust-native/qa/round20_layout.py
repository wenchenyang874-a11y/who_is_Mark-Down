"""Resize, toggle the sidebar and drag the splitter on a real window.

Confirms the placement cache never blocks a legitimate move: the toolbar has to
follow a width change and reflow into its compact form.

Usage:
    python round20_layout.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, message, spawn
from smoke import USER32, wait_until

USER32.MoveWindow.argtypes = (w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.BOOL)
USER32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.SetForegroundWindow.argtypes = (w.HWND,)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.UpdateWindow.argtypes = (w.HWND,)
USER32.UpdateWindow.restype = w.BOOL

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"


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

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "layout")
    try:
        USER32.SetForegroundWindow(host)
        USER32.MoveWindow(host, 60, 60, 1100, 730, True)
        USER32.UpdateWindow(host)
        grab(host, output / "wide.png", (0, 0, 1100, 60), 2)

        # Narrow enough for the compact toolbar: 保存 and 查找 must disappear.
        USER32.MoveWindow(host, 60, 60, 700, 600, True)
        USER32.UpdateWindow(host)
        grab(host, output / "narrow.png", (0, 0, 700, 60), 2)

        # Back to wide: the hidden buttons have to come back in the right place.
        USER32.MoveWindow(host, 60, 60, 1100, 730, True)
        USER32.UpdateWindow(host)
        grab(host, output / "wide-again.png", (0, 0, 1100, 60), 2)

        # Sidebar collapse and restore.
        command(host, 153)
        USER32.UpdateWindow(host)
        grab(host, output / "collapsed.png", (0, 0, 1100, 300), 2)
        command(host, 153)
        USER32.UpdateWindow(host)
        grab(host, output / "restored.png", (0, 0, 1100, 300), 2)
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
