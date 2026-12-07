"""Verify owned image viewer placement and state across opens and restarts."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from PIL import Image

from round2 import command, event, message, spawn
from round4_render import preview_picture, repaint
from round7_viewer import VIEWER, find_color, finish, pack
from round13_scroll import bounds
from smoke import USER32, matching_window, wait_until


COLOR = (35, 143, 102)
USER32.IsZoomed.argtypes = (w.HWND,)
USER32.IsZoomed.restype = w.BOOL
USER32.MonitorFromWindow.argtypes = (w.HWND, w.DWORD)
USER32.MonitorFromWindow.restype = w.HANDLE
MONITOR_CALLBACK = ct.WINFUNCTYPE(w.BOOL, w.HANDLE, w.HDC, ct.POINTER(w.RECT), w.LPARAM)
USER32.EnumDisplayMonitors.argtypes = (w.HDC, ct.POINTER(w.RECT), MONITOR_CALLBACK, w.LPARAM)


class MonitorInfo(ct.Structure):
    _fields_ = [("size", w.DWORD), ("full", w.RECT), ("work", w.RECT), ("flags", w.DWORD)]


USER32.GetMonitorInfoW.argtypes = (w.HANDLE, ct.POINTER(MonitorInfo))


def monitor_work(monitor):
    info = MonitorInfo(size=ct.sizeof(MonitorInfo))
    assert USER32.GetMonitorInfoW(monitor, ct.byref(info))
    return info.work


def work_area(window):
    return monitor_work(USER32.MonitorFromWindow(window, 2))


def other_monitor(window):
    current = USER32.MonitorFromWindow(window, 2)
    monitors = []

    @MONITOR_CALLBACK
    def collect(monitor, _dc, _rect, _data):
        if monitor != current:
            monitors.append(monitor)
        return True

    assert USER32.EnumDisplayMonitors(None, None, collect, 0)
    return monitors[0] if monitors else None


def within(work, rect):
    return (work.left <= rect.left <= rect.right <= work.right
            and work.top <= rect.top <= rect.bottom <= work.bottom)


def center_check(host, viewer):
    rect, owner, work = bounds(viewer), bounds(host), work_area(host)
    width, height = rect.right - rect.left, rect.bottom - rect.top
    expected_x = min(max((owner.left + owner.right - width) // 2, work.left), work.right - width)
    expected_y = min(max((owner.top + owner.bottom - height) // 2, work.top), work.bottom - height)
    assert within(work, rect)
    assert abs(expected_x - rect.left) <= 1 and abs(expected_y - rect.top) <= 1


def open_picture(host, preview, child, screenshot):
    repaint(preview)
    hit = pack(*find_color(preview_picture(host, preview, screenshot), COLOR))
    message(preview, 0x0201, 1, hit)
    message(preview, 0x0202, 0, hit)
    viewer = wait_until(lambda: matching_window(child.pid, VIEWER), child)
    assert USER32.GetWindow(viewer, 4) == host
    return viewer


def exercise(exe, out):
    source = out / "图片窗口.md"
    Image.new("RGB", (210, 100), COLOR).save(out / "测试图.png")
    source.write_text("![测试图](测试图.png)\n", encoding="utf-8")
    child, host, editor, preview, log = spawn(exe, out, source)
    checked_second_display = False
    stored_size = None
    try:
        wait_until(lambda: event(log, "appearance_loaded"), child)
        command(host, 125)
        wait_until(lambda: not USER32.IsWindowVisible(editor)
                   and event(log, "preview_graphics_drawn"), child)
        work = work_area(host)
        assert USER32.MoveWindow(host, work.left + 30, work.top + 40, 680, 550, True)
        viewer = open_picture(host, preview, child, out / "initial.png")
        center_check(host, viewer)
        dpi = USER32.GetDpiForWindow(viewer)
        stored_size = ((704 * 96 + dpi // 2) // dpi, (460 * 96 + dpi // 2) // dpi)
        assert USER32.MoveWindow(viewer, work.left + 90, work.top + 80, 704, 460, True)
        before = bounds(viewer)
        assert USER32.MoveWindow(host, work.left + 134, work.top + 108, 680, 550, True)
        after = bounds(viewer)
        assert (after.left - before.left, after.top - before.top) == (104, 68)
        assert (after.right - after.left, after.bottom - after.top) == (704, 460)
        message(viewer, 0x0010)
        wait_until(lambda: not matching_window(child.pid, VIEWER), child)

        assert USER32.MoveWindow(host, work.right - 680, work.bottom - 550, 680, 550, True)
        viewer = open_picture(host, preview, child, out / "moved-owner.png")
        center_check(host, viewer)
        rect = bounds(viewer)
        assert (rect.right - rect.left, rect.bottom - rect.top) == (704, 460)
        first_monitor = USER32.MonitorFromWindow(host, 2)
        secondary = other_monitor(host)
        if secondary:
            other = monitor_work(secondary)
            assert USER32.MoveWindow(host, other.left + 40, other.top + 45, 680, 550, True)
            wait_until(lambda: USER32.MonitorFromWindow(viewer, 2) == secondary, child)
            center_check(host, viewer)
        message(viewer, 0x0112, 0xF030)
        wait_until(lambda: USER32.IsZoomed(viewer), child)
        if secondary:
            assert USER32.MoveWindow(host, work.left + 64, work.top + 64, 680, 550, True)
            wait_until(lambda: USER32.MonitorFromWindow(viewer, 2) == first_monitor, child)
            assert USER32.IsZoomed(viewer)
            checked_second_display = True
        message(viewer, 0x0010)
        wait_until(lambda: not matching_window(child.pid, VIEWER), child)
        if secondary:
            other = monitor_work(secondary)
            assert USER32.MoveWindow(host, other.left + 90, other.top + 75, 680, 550, True)
        viewer = open_picture(host, preview, child, out / "maximized-owner.png")
        wait_until(lambda: USER32.IsZoomed(viewer), child)
        assert USER32.MonitorFromWindow(host, 2) == USER32.MonitorFromWindow(viewer, 2)
    finally:
        # The owner closes while its maximized viewer is still open.
        finish(child, host, editor, out)

    saved = json.loads((out / "state" / "window.json").read_text(encoding="utf-8"))["picture_window"]
    assert saved == {"width": stored_size[0], "height": stored_size[1], "maximized": True}, saved
    child, host, editor, preview, log = spawn(exe, out, source, label="restart")
    try:
        wait_until(lambda: event(log, "appearance_loaded") and event(log, "preview_graphics_drawn"), child)
        viewer = open_picture(host, preview, child, out / "restart.png")
        wait_until(lambda: USER32.IsZoomed(viewer), child)
        assert USER32.MonitorFromWindow(host, 2) == USER32.MonitorFromWindow(viewer, 2)
        message(viewer, 0x0112, 0xF120)
        wait_until(lambda: not USER32.IsZoomed(viewer), child)
        rect = bounds(viewer)
        dpi = USER32.GetDpiForWindow(viewer)
        assert abs(rect.right - rect.left - saved["width"] * dpi // 96) <= 1
        assert abs(rect.bottom - rect.top - saved["height"] * dpi // 96) <= 1
        return {"owner_movement_px": [104, 68], "restored": saved,
                "maximized_reopen": True, "maximized_restart": True,
                "second_display_checked": checked_second_display}
    finally:
        finish(child, host, editor, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    evidence = exercise(args.exe.resolve(), out)
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(evidence)


if __name__ == "__main__":
    main()
