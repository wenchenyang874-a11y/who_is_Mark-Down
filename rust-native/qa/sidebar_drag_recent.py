"""Regression checks for migrated recent entries and fast sidebar drags."""
import ctypes
import json
import sys
import time
from pathlib import Path

from PIL import Image, ImageChops
from round3 import TV_STATE
from round2 import spawn, message, event
from round8_appearance import item
from round10_workspace import close
from round21_flicker import box_of, grab
from round17_split_math import visible_client, USER32, w
from smoke import wait_until


def exercise(exe, out, duplicate):
    state = out / "state"
    state.mkdir(parents=True)
    source = out / "笔记.md"
    source.write_text("# Test\n\nHello\n" * 50, encoding="utf8")
    recent = state / "recent.json"
    paths = [str(source), str(out / "missing.md")]
    if duplicate:
        paths.append("\\\\?\\" + str(source))
    recent.write_text(json.dumps(paths), encoding="utf8")
    child, host, editor, preview, log = spawn(exe, out)
    try:
        if duplicate:
            ctypes.windll.user32.ShowWindow(host, 3)
        wait_until(lambda: event(log, "preview_first_draw"), child)
        def sample(output):
            if "--visible" in sys.argv:
                return visible_client(host, output)[0]
            # Window DCs omit DirectWrite surfaces. Only compare GDI pixels.
            data = grab((0, 0, 970, 550), host)
            image = Image.frombytes("RGB", (970, 550), data, "raw", "BGRX")
            image.save(output)
            return image

        if "--gdi" in sys.argv:
            message(editor, 2630, 0)  # SCI_SETTECHNOLOGY, test window only
        time.sleep(.3)
        message(item(host, 151), 245)
        tree = item(host, 155)
        wait_until(lambda: message(tree, 0x1105) == 2, child)
        first = message(tree, 0x110A, 0)
        height = message(tree, 0x111C)
        for row in (0, 0, 1):
            pt = ((row * height + height // 2) << 16) + box_of(tree)[2] - 20
            message(tree, 513, 1, pt)
            message(tree, 514, 0, pt)
            time.sleep(.45)
            assert message(tree, 0x1105) == 2
            assert len(json.loads(recent.read_text("utf8"))) == 2
            assert message(tree, 0x110A, 9) == first
            assert message(tree, TV_STATE, first, 16) & 16
            assert message(editor, 2006) == source.stat().st_size
        assert event(log, "operation_failed")["details"]["kind"] == "NotFound"
        splitter = item(host, 158)
        origin = box_of(splitter)[0]
        for step in (25, 35, 20):
            message(splitter, 513, 1, 655363)
            for offset in (1, 2, 3, 4, 5, 6, 5, 4, 3, 2, 1, 0, 2):
                dx = origin + step * offset - box_of(splitter)[0] + 3
                message(splitter, 512, 1, 655360 + (dx & 65535))
                if offset == 6:
                    time.sleep(.035)
                    sample(out / f"moving-{step}.png")
            message(splitter, 514, 0, 655363)
            assert abs(box_of(splitter)[0] - origin - 2 * step) <= 1

        up = sample(out / "release.png")
        time.sleep(.8)
        idle = sample(out / "idle.png")
        ctypes.windll.user32.RedrawWindow(host, None, None, 0x185)
        time.sleep(.3)
        reference = sample(out / "reference.png")
        for label, frame in (("release", up), ("idle", idle)):
            diff = ImageChops.difference(frame, reference)
            print(label, diff.getbbox())
            # The drag buffer and native idle DC round glyph edges differently.
            # Permit a single channel step only inside the tree's client area.
            x, y, _, _ = box_of(tree)
            origin_pt = w.POINT()
            assert USER32.ClientToScreen(host, ctypes.byref(origin_pt))
            client = w.RECT()
            assert USER32.GetClientRect(tree, ctypes.byref(client))
            x, y = x - origin_pt.x, y - origin_pt.y
            region = (x, y, x + client.right, y + client.bottom)
            tree_diff = diff.crop(region)
            assert max(hi for _, hi in tree_diff.getextrema()) <= 1
            diff.paste((0, 0, 0), region)
            assert not diff.crop((0, 40, 960, 127)).getbbox()
            assert not diff.crop((0, 127, 240, 530)).getbbox()
            if "--gdi" in sys.argv:
                assert not diff.crop((330, 160, 620, 530)).getbbox()
        assert event(log, "splitter_drag")["details"]["layouts"] < 13
    finally:
        close(child, host, out)


if __name__ == "__main__":
    for duplicate in (False, True):
        exercise(Path(sys.argv[1]), Path(sys.argv[2]) / str(duplicate), duplicate)
