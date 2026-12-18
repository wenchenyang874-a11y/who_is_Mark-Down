"""Sample a control from the screen while an interaction runs, to catch flicker.

Flicker is a temporal artifact: a still screenshot cannot show it. This script
bit-blits a rectangle straight from the screen at roughly 60 Hz while an
interaction runs, then measures how much non-background content each frame has.

A repaint that erases and redraws shows up as one or more frames whose content
collapses to the flat background while both neighbours still show the control.

Usage:
    python round21_flicker.py <EXE> <output-dir> --sidebar
    python round21_flicker.py <EXE> <output-dir> --card
    python round21_flicker.py <EXE> <output-dir> --button
"""

import argparse
import ctypes as ct
import statistics
import time
from concurrent.futures import ThreadPoolExecutor
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from round2 import command, spawn
from smoke import USER32, matching_window, wait_until

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
APPEARANCE = "WimdAppearance"
FIND = 170
FIND_CLOSE = 205
APPEARANCE_COMMAND = 129
SIDEBAR_PANEL = 157
FIRST_CARD = 450

user32 = ct.WinDLL("user32", use_last_error=True)
gdi32 = ct.WinDLL("gdi32", use_last_error=True)

user32.GetDC.argtypes = (w.HWND,)
user32.GetDC.restype = w.HDC
user32.ReleaseDC.argtypes = (w.HWND, w.HDC)
user32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
user32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
user32.GetDlgItem.restype = w.HWND
user32.WindowFromPoint.argtypes = (w.POINT,)
user32.WindowFromPoint.restype = w.HWND
user32.GetAncestor.argtypes = (w.HWND, w.UINT)
user32.GetAncestor.restype = w.HWND
user32.SetForegroundWindow.argtypes = (w.HWND,)
user32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
user32.SetCursorPos.argtypes = (ct.c_int, ct.c_int)
user32.mouse_event.argtypes = (w.DWORD, w.DWORD, w.DWORD, w.DWORD, ct.c_void_p)

gdi32.CreateCompatibleDC.argtypes = (w.HDC,)
gdi32.CreateCompatibleDC.restype = w.HDC
gdi32.CreateCompatibleBitmap.argtypes = (w.HDC, ct.c_int, ct.c_int)
gdi32.CreateCompatibleBitmap.restype = w.HBITMAP
gdi32.SelectObject.argtypes = (w.HDC, w.HGDIOBJ)
gdi32.SelectObject.restype = w.HGDIOBJ
gdi32.DeleteObject.argtypes = (w.HGDIOBJ,)
gdi32.DeleteDC.argtypes = (w.HDC,)
gdi32.BitBlt.argtypes = (w.HDC, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.HDC, ct.c_int, ct.c_int, w.DWORD)
gdi32.GetDIBits.argtypes = (w.HDC, w.HBITMAP, w.UINT, w.UINT, ct.c_void_p, ct.c_void_p, w.UINT)

SRCCOPY = 0x00CC0020
LEFTDOWN = 0x0002
LEFTUP = 0x0004


class BitmapInfo(ct.Structure):
    _fields_ = [
        ("size", w.DWORD), ("width", w.LONG), ("height", w.LONG),
        ("planes", w.WORD), ("bits", w.WORD), ("compression", w.DWORD),
        ("image_size", w.DWORD), ("x", w.LONG), ("y", w.LONG),
        ("used", w.DWORD), ("important", w.DWORD),
    ]


def grab(box, window=None):
    left, top, width, height = box
    screen = user32.GetDC(window)
    memory = gdi32.CreateCompatibleDC(screen)
    bitmap = gdi32.CreateCompatibleBitmap(screen, width, height)
    previous = gdi32.SelectObject(memory, bitmap)
    try:
        assert gdi32.BitBlt(memory, 0, 0, width, height, screen, left, top, SRCCOPY)
        gdi32.SelectObject(memory, previous)
        info = BitmapInfo(ct.sizeof(BitmapInfo), width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
        buffer = ct.create_string_buffer(width * height * 4)
        assert gdi32.GetDIBits(memory, bitmap, 0, height, buffer, ct.byref(info), 0) == height
        return buffer.raw
    finally:
        gdi32.SelectObject(memory, previous)
        gdi32.DeleteObject(bitmap)
        gdi32.DeleteDC(memory)
        user32.ReleaseDC(window, screen)


def background(pixels):
    """Most common pixel value, i.e. the flat surface behind the content."""
    counts = {}
    for index in range(0, len(pixels), 4):
        key = pixels[index : index + 3]
        counts[key] = counts.get(key, 0) + 1
    return max(counts, key=counts.get)


def content(pixels, base):
    """Pixels that differ from the flat background."""
    count = 0
    for index in range(0, len(pixels), 4):
        if (
            abs(pixels[index] - base[0]) > 8
            or abs(pixels[index + 1] - base[1]) > 8
            or abs(pixels[index + 2] - base[2]) > 8
        ):
            count += 1
    return count


def box_of(control):
    rect = w.RECT()
    assert user32.GetWindowRect(control, ct.byref(rect))
    return rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top


def owns_point(window, x, y):
    return user32.GetAncestor(user32.WindowFromPoint(w.POINT(x, y)), 2) == window


def visible_box(window, box):
    x, y, width, height = box
    return width > 4 and height > 4 and all(
        owns_point(window, px, py)
        for px in (x + 2, x + width - 3)
        for py in (y + 2, y + height - 3)
    ) and owns_point(window, x + width // 2, y + height // 2)


def sample(read, action, lead=0.24, tail=0.24):
    """Timestamp each screen read while input runs on another thread."""
    def interact():
        time.sleep(lead)
        start = time.perf_counter()
        action()
        return start, time.perf_counter()

    frames = []
    with ThreadPoolExecutor(max_workers=1) as pool:
        task = pool.submit(interact)
        interval = None
        while interval is None or time.perf_counter() < interval[1] + tail:
            before = time.perf_counter()
            value = read()
            after = time.perf_counter()
            if value is not None:
                frames.append((before, after, value))
            if interval is None and task.done():
                interval = task.result()
            time.sleep(0.006)
    start, end = interval
    if not any(start <= a <= b <= end for a, b, _ in frames):
        raise RuntimeError("No unobscured screen frame during the action")
    return frames, start, end


def report(label, frames, start, end, output, box):
    base = background(frames[-1][2])
    values = [content(pixels, base) for _, _, pixels in frames]
    before = [v for v, (_, b, _) in zip(values, frames) if b < start]
    after = [v for v, (a, _, _) in zip(values, frames) if a > end]
    if not before or not after or min(statistics.median(before), statistics.median(after)) < 12:
        raise RuntimeError(f"{label}: missing stable control content before or after input")
    steady = min(statistics.median(before), statistics.median(after))
    flashes = [i for i, v in enumerate(values) if v < steady * 0.4]
    during = sum(start <= a <= b <= end for a, b, _ in frames)
    print(f"{label}: frames={len(frames)} during={during} steady={steady:.0f} flashes={len(flashes)}")
    for index in flashes[:6]:
        Image.frombytes("RGB", (box[2], box[3]), frames[index][2], "raw", "BGRX").save(
            output / f"{label}-flash-{index}.png"
        )
    return len(flashes)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--sidebar", action="store_true")
    mode.add_argument("--card", action="store_true")
    mode.add_argument("--button", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "flicker")
    try:
        USER32.SetForegroundWindow(host)
        time.sleep(0.8)
        if args.card:
            command(host, APPEARANCE_COMMAND)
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
            time.sleep(0.6)
            box = box_of(user32.GetDlgItem(settings, FIRST_CARD))

            def sweep():
                for step in range(16):
                    user32.SetCursorPos(
                        box[0] + 10 + step * (box[2] - 20) // 15, box[1] + box[3] // 2
                    )
                    time.sleep(0.02)

            owner, label, action = settings, "card", sweep
        elif args.button:
            button = user32.GetDlgItem(host, FIND)
            box = box_of(button)

            def click():
                # Two presses: the second one re-opens the bar after the first
                # click's own repaint has settled.
                for _ in range(2):
                    point = w.POINT(box[0] + box[2] // 2, box[1] + box[3] // 2)
                    if user32.WindowFromPoint(point) != button:
                        raise RuntimeError("Find button is obscured")
                    user32.SetCursorPos(point.x, point.y)
                    user32.mouse_event(LEFTDOWN, 0, 0, 0, None)
                    user32.mouse_event(LEFTUP, 0, 0, 0, None)
                    time.sleep(0.22)

            owner, label, action = host, "button", click
        else:
            box = box_of(user32.GetDlgItem(host, SIDEBAR_PANEL))

            def toggle():
                command(host, FIND)
                time.sleep(0.30)
                command(host, FIND_CLOSE)

            owner, label, action = host, "sidebar", toggle

        def read():
            if not visible_box(owner, box):
                raise RuntimeError(f"{label}: obscured capture rectangle")
            return grab(box)

        return int(report(label, *sample(read, action), output, box) != 0)
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    raise SystemExit(main())
