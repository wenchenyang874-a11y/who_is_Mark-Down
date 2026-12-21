"""Switch themes repeatedly and watch the process GDI object count.

Every decoration allocates a scratch DIB and cached masks, so a leak would show
up as a rising handle count that never returns after the theme settles.

Usage:
    python round20_gdi.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
import json
from ctypes import wintypes as w
from pathlib import Path

from round2 import command, spawn
from smoke import USER32, matching_window, wait_until

USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.SetForegroundWindow.argtypes = (w.HWND,)

kernel = ct.WinDLL("kernel32", use_last_error=True)
user32 = ct.WinDLL("user32", use_last_error=True)
kernel.OpenProcess.argtypes = (w.DWORD, w.BOOL, w.DWORD)
kernel.OpenProcess.restype = w.HANDLE
user32.GetGuiResources.argtypes = (w.HANDLE, w.DWORD)
user32.GetGuiResources.restype = w.DWORD

GR_GDIOBJECTS = 0
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
APPEARANCE = "WimdAppearance"
THEMES = [450, 452, 450, 452, 450, 452]


def records(path):
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1] if line]


def gdi_objects(process_id):
    handle = kernel.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, process_id)
    if not handle:
        return -1
    try:
        return user32.GetGuiResources(handle, GR_GDIOBJECTS)
    finally:
        kernel.CloseHandle(handle)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cycles", type=int, default=1, help="Repeat the six theme changes")
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("--cycles must be positive")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    child, host, editor, preview, log = spawn(args.exe, output, FIXTURE, "gdi")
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
        start = gdi_objects(child.pid)
        samples = []
        for index, theme in enumerate(THEMES * args.cycles):
            before = len([r for r in records(log) if r["stage"] == "appearance_applied"])
            command(settings, theme)
            command(settings, 407)
            wait_until(
                lambda: len([r for r in records(log) if r["stage"] == "appearance_applied"]) > before,
                child,
            )
            samples.append(gdi_objects(child.pid))
            print(f"switch {index + 1} theme={theme} gdi={samples[-1]}")
        command(settings, 2)
        wait_until(lambda: not matching_window(child.pid, APPEARANCE), child)
        settled = gdi_objects(child.pid)
        print(f"start={start} settled={settled} peak={max(samples)}")
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
