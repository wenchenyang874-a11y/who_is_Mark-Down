"""Measure first paint on the visible desktop, without PrintWindow or forced redraws."""
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
import subprocess
import sys
import time

from PIL import Image
from round2 import event, spawn
from round21_flicker import box_of, grab, user32
from smoke import USER32, matching_window, wait_until


def measure(child, pid, out, name):
    hwnd = wait_until(lambda: matching_window(pid, "WimdNativeProbe"), child)
    frames = []
    start = time.perf_counter()
    try:
        while time.perf_counter() - start < 1.2:
            left, top, width, height = box_of(hwnd)
            x, y = left + 22, top + 42
            if width > 480 and height > 250 and all(
                user32.GetAncestor(user32.WindowFromPoint(w.POINT(a, b)), 2) == hwnd
                for a in (x, x + 299) for b in (y, y + 145)
            ):
                frames.append((round((time.perf_counter() - start) * 1000), grab((x, y, 300, 146))))
            time.sleep(.006)
        assert len(frames) >= 5, "test window obscured"
        samples = []
        for t, pixels in frames:
            frame = Image.frombytes("RGB", (300, 146), pixels, "raw", "BGRX")
            # Filled Open button and its label occupy the middle of this band at 96 DPI.
            pixels = frame.crop((81, 7, 136, 27))
            white = sum(n for n, rgb in pixels.getcolors(2000) if min(rgb) >= 251)
            samples.append((t, white))
        (out / f"{name}.json").write_text(json.dumps(samples))
        blank = [t for t, n in samples if n > 650]
        print(name, len(frames), "frames, blank ms", blank, "final", samples[-1])
        assert samples[-1][1] < 500
        return len(blank)
    finally:
        USER32.PostMessageW(hwnd, 16, 0, 0)
        wait_until(lambda: not matching_window(pid, "WimdNativeProbe"), child)


def main(exe, out, theme):
    out.mkdir(parents=True)
    state = out / "state"
    state.mkdir()
    (state / "appearance.json").write_text(json.dumps({"theme": theme}))
    doc = out / "sample.md"
    doc.write_bytes(("# 文档\n\n" + "## 中文标题\n\n|a|b|\n|---|---|\n|1|2|\n\n" * 500).encode())
    parent, host, editor, _, log = spawn(exe, out, doc)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), parent)
        time.sleep(.4)
        tree = USER32.GetDlgItem(host, 155)
        assert USER32.PostMessageW(tree, 0x205, 0, (15 << 16) | 70)
        wait_until(lambda: matching_window(parent.pid, "#32768"), parent)
        for key in (40, 40, 13):
            assert USER32.PostMessageW(host, 256, key, 1)
            time.sleep(.045 if key != 13 else 0)
        def launched():
            return next((int(p.stem.split("-")[-1]) for p in state.glob("native-*.jsonl")), None)
        pid = wait_until(launched, parent, 5)
        blank = measure(parent, pid, out, "recent")
        for name, args in [("direct", [doc]), ("empty", []), ("workspace", ["--workspace", out, doc])]:
            proc = subprocess.Popen([exe, "--state-dir", state, "--log", out / f"{name}.jsonl", *args])
            blank += measure(parent, proc.pid, out, name)
            assert proc.wait(timeout=5) == 0
        for log_path in [*state.glob("native-*.jsonl"), *out.glob("*.jsonl")]:
            shown = event(log_path, "window_shown")
            ready = event(log_path, "input_message_loop_ready")
            assert shown and ready and shown["sequence"] < ready["sequence"]
            if log_path.name != "empty.jsonl" and not shown["details"]["fallback"]:
                drawn = event(log_path, "preview_first_draw")
                assert drawn and drawn["sequence"] < shown["sequence"]
        assert not blank, blank
    finally:
        USER32.PostMessageW(host, 16, 0, 0)
        parent.wait(timeout=5)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
