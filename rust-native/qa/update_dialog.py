"""Only the Rust test harness supports this offline mock update session."""
from pathlib import Path
import ctypes as ct
import os
import subprocess
import sys
import time

from PIL import Image
from round2 import message
from round21_flicker import box_of, grab, visible_box
from smoke import USER32, wait_until


def run(exe, out, dark):
    out.mkdir()
    if dark:
        (out / "dark").touch()
    child = subprocess.Popen([exe, "--ignored", "update::dialog::tests::preview_dialog"],
                             env=dict(os.environ, WIMD_DIALOG_TEST=str(out)))
    try:
        wait_until(lambda: (out / "hwnd").exists() and (out / "hwnd").stat().st_size, child)
        h = int((out / "hwnd").read_text())
        primary = USER32.GetDlgItem(h, 1)
        cancel = USER32.GetDlgItem(h, 2)
        def label():
            buf = ct.create_unicode_buffer(40)
            USER32.GetWindowTextW(primary, buf, 40)
            return buf.value

        def shot(name):
            time.sleep(.09)
            box = box_of(h)
            assert visible_box(h, box)
            image = Image.frombytes("RGB", box[2:], grab(box), "raw", "BGRX")
            image.save(out / (name + ".png"))

        shot("checking")
        wait_until(lambda: label() == "下载更新", child)
        shot("offer")
        message(primary, 0xF5)
        assert not USER32.IsWindowVisible(primary)
        time.sleep(.9)
        shot("progress")
        if dark:
            message(cancel, 0xF5)
        else:
            wait_until(lambda: label() == "启动安装", child, 7)
            shot("verified")
            message(primary, 0xF5)
            wait_until(lambda: label() == "重新检查", child)
            shot("failed")
            message(primary, 0xF5)
            wait_until(lambda: label() == "下载更新", child)
            USER32.PostMessageW(cancel, 0x100, 27, 0)
        assert child.wait(timeout=4) == 0
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=4)


if __name__ == "__main__":
    base = Path(sys.argv[2]).resolve()
    base.mkdir()
    for dark in (False, True):
        run(sys.argv[1], base / ("dark" if dark else "rose"), dark)
    print("PASS update dialog, retry, cancel and Escape")
