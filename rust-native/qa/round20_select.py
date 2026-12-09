"""Select the first workspace row and capture it, to prove which path paints it.

If the row shows the rounded accent highlight the custom draw ran; if it shows
the plain system selection the tree painted itself.

Usage:
    python round20_select.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, message, spawn
from smoke import USER32, matching_window, wait_until

USER32.GetDpiForWindow.argtypes = (w.HWND,)
USER32.GetDpiForWindow.restype = w.UINT
USER32.FindWindowExW.argtypes = (w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR)
USER32.FindWindowExW.restype = w.HWND
USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.SetForegroundWindow.argtypes = (w.HWND,)
USER32.SetFocus.argtypes = (w.HWND,)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)

TVM_GETNEXTITEM = 0x110A
TVM_SELECTITEM = 0x110B
TVGN_ROOT = 0
TVGN_CARET = 9
FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "select")
    try:
        USER32.SetForegroundWindow(host)
        command(host, 150)
        tree = wait_until(
            lambda: USER32.FindWindowExW(host, None, "SysTreeView32", None), child
        )
        root = message(tree, TVM_GETNEXTITEM, TVGN_ROOT)
        print(f"root={root:#x}")
        assert root, "root item"
        message(tree, TVM_SELECTITEM, TVGN_CARET, root)
        USER32.SetFocus(tree)
        message(tree, 0x000F, 0, 0)  # WM_PAINT
        assert capture(host, output / "selected.png")
        left = USER32.GetDpiForWindow(host) // 96
        with Image.open(output / "selected.png") as image:
            image.convert("RGB").crop((0, 30, 300, 140)).resize(
                (300 * 4, 110 * 4), Image.NEAREST
            ).save(output / "selected-4x.png")
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
