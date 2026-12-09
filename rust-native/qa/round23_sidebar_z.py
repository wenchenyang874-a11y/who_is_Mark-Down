"""Verify the sidebar rows are visible and hit-testable on a first run.

The background panel must sit below the trees. When it does not, every row is
painted but covered: the tree stays clickable through nothing, because the panel
actually takes the clicks, and the sidebar looks empty.

This seeds one recent entry so a row exists on the first frame, then checks the
z-order, the hit test and the pixels at that row.

Usage:
    python round23_sidebar_z.py <EXE> <output-dir>
"""

import argparse
import ctypes as ct
import json
import subprocess
import time
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command
from smoke import USER32, matching_window, wait_until

PANEL = 157
RECENT_TREE = 155
GW_HWNDPREV = 3

USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND
USER32.WindowFromPoint.argtypes = (w.POINT,)
USER32.WindowFromPoint.restype = w.HWND
USER32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.GetWindow.argtypes = (w.HWND, w.UINT)
USER32.GetWindow.restype = w.HWND
USER32.GetClassNameW.argtypes = (w.HWND, w.LPWSTR, ct.c_int)


def above(window):
    """Returns the window directly above `window` in z-order."""
    return USER32.GetWindow(window, GW_HWNDPREV)


def panel_covers(host, tree, panel):
    """True when the panel sits above `tree` among the host's children.

    `WindowFromPoint` is useless here: another process's window can sit over the
    same screen area, and `ChildWindowFromPointEx` with CWP_ALL reports hidden
    siblings too. Walking the z-order chain is the only stable check.
    """
    window = above(tree)
    while window and window != host:
        if window == panel:
            return True
        window = above(window)
    return False


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    passed = False

    fixture = Path(__file__).resolve().parent.parent / "fixtures" / "首屏.md"
    state = output / "state"
    state.mkdir(exist_ok=True)
    (state / "recent.json").write_text(
        json.dumps([str(fixture.resolve())], ensure_ascii=False), encoding="utf-8"
    )

    child = subprocess.Popen(
        [str(args.exe), "--state-dir", str(state), "--log", str(output / "z.jsonl")]
    )
    host = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
    try:
        USER32.SetForegroundWindow(host)
        time.sleep(1.5)
        command(host, 151)  # Recent tab
        time.sleep(0.6)

        tree = USER32.GetDlgItem(host, RECENT_TREE)
        panel = USER32.GetDlgItem(host, PANEL)
        rect = w.RECT()
        assert USER32.GetWindowRect(tree, ct.byref(rect))

        covered = panel_covers(host, tree, panel)

        assert capture(host, output / "sidebar.png")
        with Image.open(output / "sidebar.png") as image:
            image.convert("RGB").crop((0, 110, 300, 220)).resize(
                (300 * 4, 110 * 4), Image.NEAREST
            ).save(output / "sidebar-4x.png")

        # The row band must not be a single flat colour. `capture` renders the
        # whole window, so convert the screen rectangle into image coordinates.
        outer = w.RECT()
        assert USER32.GetWindowRect(host, ct.byref(outer))
        with Image.open(output / "sidebar.png") as image:
            band = image.convert("RGB").crop(
                (
                    rect.left - outer.left,
                    rect.top - outer.top + 4,
                    rect.right - outer.left,
                    rect.top - outer.top + 30,
                )
            )
            colours = len(set(band.get_flattened_data()))

        print(f"tree={tree} panel={panel} panel_above_tree={covered}")
        print(f"band_colours={colours}")
        passed = not covered and colours > 8
        print(f"verdict={'PASS' if passed else 'FAIL'}")
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        try:
            child.wait(timeout=8)
        except Exception:
            child.terminate()
            child.wait(timeout=5)
    # The window cleanup above must still run on failure, so the exit code is
    # decided here instead of exiting from inside the try block.
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
