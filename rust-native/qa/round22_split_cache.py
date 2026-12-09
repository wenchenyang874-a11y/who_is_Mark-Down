"""Reproduce the stale placement cache after a split drag.

Moves the splitter with the arrow key (which commits pane geometry through the
deferred batch, bypassing the placement cache), then shrinks the client area.
The panes must not overlap: the editor's right edge has to stay at or before the
splitter, and the splitter at or before the preview.

Usage:
    python round22_split_cache.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
import time
from ctypes import wintypes as w
from pathlib import Path

from round2 import spawn
from smoke import USER32, wait_until

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
WM_KEYDOWN = 0x0100
VK_RIGHT = 0x27
VK_LEFT = 0x25

USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.MoveWindow.argtypes = (w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.BOOL)
USER32.FindWindowExW.argtypes = (w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR)
USER32.FindWindowExW.restype = w.HWND
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.SetForegroundWindow.argtypes = (w.HWND,)


def client_width(window):
    rect = w.RECT()
    assert USER32.GetClientRect(window, ct.byref(rect))
    return rect.right


def resize_client(window, width):
    """Resizes so the client area is exactly `width` pixels wide."""
    outer = w.RECT()
    inner = w.RECT()
    assert USER32.GetWindowRect(window, ct.byref(outer))
    assert USER32.GetClientRect(window, ct.byref(inner))
    frame = (outer.right - outer.left) - inner.right
    assert USER32.MoveWindow(
        window, outer.left, outer.top, width + frame, outer.bottom - outer.top, True
    )
    time.sleep(0.35)


def bounds(window):
    rect = w.RECT()
    assert USER32.GetWindowRect(window, ct.byref(rect))
    origin = w.POINT()
    return rect


def screen_rect(window):
    rect = w.RECT()
    assert USER32.GetWindowRect(window, ct.byref(rect))
    return rect.left, rect.right


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    passed = False

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "split")
    try:
        USER32.SetForegroundWindow(host)
        time.sleep(0.5)
        splitter = wait_until(
            lambda: USER32.FindWindowExW(host, None, "WimdNativeSplitter", None), child
        )
        resize_client(host, 1244)
        print(f"client={client_width(host)} editor={screen_rect(editor)} preview={screen_rect(preview)}")

        # Right arrow: ratio += 25, committed through move_split_panes.
        USER32.PostMessageW(splitter, WM_KEYDOWN, VK_RIGHT, 0)
        time.sleep(0.45)
        print(f"after key  editor={screen_rect(editor)} preview={screen_rect(preview)} splitter={screen_rect(splitter)}")

        resize_client(host, 1198)
        time.sleep(0.45)
        left_editor = screen_rect(editor)
        left_preview = screen_rect(preview)
        left_splitter = screen_rect(splitter)
        print(f"after size editor={left_editor} preview={left_preview} splitter={left_splitter}")

        overlap = left_editor[1] - left_preview[0]
        print(f"editor.right={left_editor[1]} preview.left={left_preview[0]} overlap={overlap}")
        print(f"splitter.left={left_splitter[0]} (expected at or after editor.right)")
        passed = overlap <= 0 and left_splitter[0] >= left_editor[1] - 1
        print(f"verdict={'PASS' if passed else 'FAIL'}")
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)
    # Cleanup must run even when the check fails, so the exit code is decided
    # after the window is gone rather than from inside the try block.
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
