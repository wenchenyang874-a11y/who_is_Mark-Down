"""Exercise themed sidebar tips with an isolated profile and synthetic documents."""
import sys
import time
from pathlib import Path

from PIL import Image
from smoke import USER32, matching_window, wait_until
from round2 import event, message, spawn
from round2_dialogs import file_dialog
from round6_editing import focus_of
from round8_appearance import apply, begin, item, select_theme
from round10_workspace import close
from round21_flicker import box_of, grab


def exercise(exe, out):
    folder = out / "项目资料"
    folder.mkdir(parents=True)
    path = folder / "长文件名与中文路径 & Markdown 笔记.md"
    path.write_text("# 第一章 语音处理 & Markdown 🎵\n\n## " + "长章节标题" * 15 + "\n", encoding="utf8")
    child, host, _, _, log = spawn(exe, out, path)
    popup = lambda: matching_window(child.pid, "Static")
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        for theme in (1, 8):
            settings = begin(child, host)
            select_theme(settings, theme)
            apply(child, settings, log, close=True)
            for tab in (150, 151, 152):
                message(item(host, tab), 0xF5)
                tree = item(host, tab + 4)
                if theme == 1 and tab == 150:
                    assert USER32.PostMessageW(item(host, 107), 0xF5, 0, 0)
                    file_dialog(child, folder, folder=True)
                wait_until(lambda: message(tree, 0x1105) >= (1 if tab == 151 else 2), child)
                assert not message(tree, 0x1119)
                focus = focus_of(host)
                height = message(tree, 0x111C)
                for row in range(1 if tab == 151 else 2):
                    message(tree, 0x200, 0, ((row * height + height // 2) << 16) + 75)
                    assert not popup()
                    tip = wait_until(popup, child)
                    time.sleep(0.08)
                    assert focus_of(host) == focus
                    x, y, w, h = box_of(tip)
                    assert y >= box_of(tree)[1] + (row + 1) * height
                    data = grab((0, 0, w, h), tip)
                    img = Image.frombytes("RGB", (w, h), data, "raw", "BGRX")
                    assert len(img.getcolors(65536) or []) > 8
                    img.save(out / f"{theme}-{tab}-{row}.png")
                message(tree, 0x115, 1)
                assert not popup()
                message(tree, 0x2A3)
                message(tree, 0x200, 0, 12 << 16 | 75)
                message(tree, 0x2A3)
                time.sleep(0.45)
                assert not popup()
                print("PASS", theme, tab, flush=True)
    finally:
        close(child, host, out)


if __name__ == "__main__":
    exercise(*map(Path, sys.argv[1:]))
