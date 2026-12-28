"""Check the portable app's two splitter classes and layout in a hidden host."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
import subprocess

from round2 import USER32 as u, event, message, spawn, terminal
from round6_editing import ThreadInfo
from smoke import wait_until

u.GetClassLongW.argtypes = (w.HWND, ct.c_int)
u.ClientToScreen.argtypes = (w.HWND, ct.POINTER(w.POINT))
u.SetWindowPos.argtypes = (w.HWND, w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.UINT)
u.SetProcessDpiAwarenessContext(w.HANDLE(-4))
DOWN, UP, DOUBLE, MOVE = 0x201, 0x202, 0x203, 0x200
POINT = (32 << 16) | 2


def bounds(hwnd):
    r = w.RECT()
    assert u.GetWindowRect(hwnd, ct.byref(r))
    return r.left, r.right


def capture_of(hwnd):
    info = ThreadInfo()
    info.size = ct.sizeof(info)
    assert u.GetGUIThreadInfo(u.GetWindowThreadProcessId(hwnd, None), ct.byref(info))
    return info.capture


def double_click(bar):
    before = bounds(bar)
    message(bar, DOWN, 1, POINT)
    message(bar, UP, 0, POINT)
    assert bounds(bar) == before
    message(bar, DOUBLE, 1, POINT)
    try:
        assert capture_of(bar) == bar
        # The bar can move out from under the pointer on the second press.
        # Motion and a queued drag timer must not undo the reset.
        message(bar, MOVE, 1, POINT + 50)
        message(bar, 0x113, 1)
    finally:
        message(bar, UP, 0, POINT)
    assert not capture_of(bar)


def exercise(exe, out):
    state = out / "state"
    state.mkdir(parents=True, exist_ok=False)
    config = state / "window.json"
    config.write_text(json.dumps(dict(width=1160, ratio=585, sidebar_width=302)), encoding="utf-8")
    startup = subprocess.STARTUPINFO(dwFlags=subprocess.STARTF_USESHOWWINDOW, wShowWindow=0)
    child, host, editor, preview, log = spawn(exe, out, startupinfo=startup)
    try:
        wait_until(lambda: event(log, "window_shown"), child)
        assert not u.IsWindowVisible(host)
        split = u.FindWindowExW(host, None, "WimdNativeSplitter", None)
        side = u.FindWindowExW(host, None, "WimdSidebarSplitter", None)
        # A directly sent double-click alone cannot catch a missing CS_DBLCLKS.
        assert split and side and all(u.GetClassLongW(h, -26) & 8 for h in (split, side))
        assert all(not (u.GetClassLongW(h, -26) & 8) for h in (host, preview))
        dpi = u.GetDpiForWindow(host)

        def px(value):
            return value * dpi // 96

        def sidebar_width():
            origin = w.POINT()
            assert u.ClientToScreen(host, ct.byref(origin))
            return bounds(side)[0] - origin.x + px(3)

        def balanced():
            a, b = bounds(editor), bounds(preview)
            assert a[1] <= bounds(split)[0] < bounds(split)[1] <= b[0]
            assert abs((a[1] - a[0]) - (b[1] - b[0])) <= 1, (a, b)

        assert sidebar_width() == px(302)
        for bar in (split, side):
            before = bounds(bar)
            message(bar, DOWN, 1, POINT)
            message(bar, MOVE, 1, POINT + px(29))
            message(bar, UP, 0, POINT + px(29))
            assert bounds(bar) != before
        custom = sidebar_width()
        double_click(split)
        balanced()
        assert sidebar_width() == custom
        message(split, 0x100, 0x27)  # right arrow
        double_click(side)
        assert sidebar_width() == px(232)
        a, b = bounds(editor), bounds(preview)
        assert a[1] - a[0] > b[1] - b[0]
        double_click(split)
        balanced()
        for bar in (split, side):
            previous = bounds(bar)
            double_click(bar)
            assert bounds(bar) == previous
        # Narrow overlay, then dock again. Never show or activate the host.
        for width in (810, 1160):
            assert u.SetWindowPos(host, None, 0, 0, px(width), px(700), 0x16)
            if width == 810:
                message(host, 0x111, 153)
                message(side, 0x100, 0x27)
                assert sidebar_width() == px(257)
                double_click(side)
            assert sidebar_width() == px(232)
            balanced()
        assert not u.IsWindowVisible(host)
    finally:
        u.PostMessageW(host, 0x10, 0, 0)
        assert terminal(child, out) == 0
    saved = json.loads(config.read_text(encoding="utf-8"))
    assert (saved["ratio"], saved["sidebar_width"]) == (500, 232)
    print(f"PASS hidden splitters, independent resets, drag, keys, overlay, persistence ({dpi} dpi)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    exercise(args.exe.resolve(), args.out.resolve())
