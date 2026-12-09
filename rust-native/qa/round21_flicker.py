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
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from round2 import command, spawn
from smoke import USER32, matching_window, wait_until

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
APPEARANCE = "WimdAppearance"
FIND = 170
FIND_CLOSE = 171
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


def grab(box):
    left, top, width, height = box
    screen = user32.GetDC(None)
    memory = gdi32.CreateCompatibleDC(screen)
    bitmap = gdi32.CreateCompatibleBitmap(screen, width, height)
    previous = gdi32.SelectObject(memory, bitmap)
    try:
        assert gdi32.BitBlt(memory, 0, 0, width, height, screen, left, top, SRCCOPY)
        info = BitmapInfo(ct.sizeof(BitmapInfo), width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
        buffer = ct.create_string_buffer(width * height * 4)
        assert gdi32.GetDIBits(memory, bitmap, 0, height, buffer, ct.byref(info), 0) == height
        return buffer.raw
    finally:
        gdi32.SelectObject(memory, previous)
        gdi32.DeleteObject(bitmap)
        gdi32.DeleteDC(memory)
        user32.ReleaseDC(None, screen)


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


def sample(box, lead, action, tail):
    frames = []
    started = time.perf_counter()
    while time.perf_counter() - started < lead:
        frames.append(grab(box))
    action()
    mark = len(frames)
    while time.perf_counter() - started < lead + tail:
        frames.append(grab(box))
    return frames, mark


def report(label, frames, mark, output, box):
    base = background(frames[-1])
    values = [content(pixels, base) for pixels in frames]
    settled = values[mark:]
    steady = statistics.median(settled) if settled else 0
    # A flash is a frame that loses most of its content relative to the state it
    # sits in, with real content on both sides.
    flashes = []
    for index in range(1, len(values) - 1):
        neighbours = max(values[index - 1], values[index + 1])
        if neighbours > steady * 0.35 and values[index] < neighbours * 0.55:
            flashes.append((index, values[index], neighbours))
    print(
        f"{label}: frames={len(frames)} steady={steady:.0f} "
        f"min_after_action={min(settled) if settled else 0} flashes={len(flashes)}"
    )
    for index, value, neighbours in flashes[:6]:
        print(f"  frame {index}: content={value} neighbours={neighbours}")
        Image.frombytes("RGB", (box[2], box[3]), frames[index], "raw", "BGRX").save(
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

            frames, mark = sample(box, 0.30, sweep, 0.70)
            report("card", frames, mark, output, box)
        elif args.button:
            button = user32.GetDlgItem(host, FIND)
            box = box_of(button)

            def click():
                # Two presses: the second one re-opens the bar after the first
                # click's own repaint has settled.
                for _ in range(2):
                    user32.SetCursorPos(box[0] + box[2] // 2, box[1] + box[3] // 2)
                    user32.mouse_event(LEFTDOWN, 0, 0, 0, None)
                    user32.mouse_event(LEFTUP, 0, 0, 0, None)
                    time.sleep(0.22)

            frames, mark = sample(box, 0.30, click, 0.80)
            report("button", frames, mark, output, box)
        else:
            box = box_of(user32.GetDlgItem(host, SIDEBAR_PANEL))

            def toggle():
                command(host, FIND)
                time.sleep(0.30)
                command(host, FIND_CLOSE)

            frames, mark = sample(box, 0.30, toggle, 0.80)
            report("sidebar", frames, mark, output, box)
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
