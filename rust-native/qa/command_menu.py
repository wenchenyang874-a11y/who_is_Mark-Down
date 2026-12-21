"""Check the themed HMENU hierarchy with keyboard input and real window captures."""
import ctypes as ct
import sys
import time
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import event, message, spawn
from round8_appearance import MenuInfo, USER32, apply, begin, item, select_theme
from round10_workspace import check_toolbars, close
from round21_flicker import box_of
from smoke import matching_window, wait_until


def exercise(exe, out):
    out.mkdir(parents=True)
    doc = out / "menu.md"
    doc.write_text("# 菜单测试\n\n中文正文\n", encoding="utf-8")
    child, host, editor, preview, log = spawn(exe, out, doc)

    def popup():
        return matching_window(child.pid, "#32768")

    def key(code):
        assert USER32.PostMessageW(host, 256, code, 1)
        time.sleep(.12)

    def bounds():
        win = wait_until(popup, child)
        x, _, width, _ = box_of(win)
        return x, x + width

    def snapshot(name, count, checked=(), disabled=(), parent=None):
        window = wait_until(popup, child)
        if parent:
            left, right = bounds()
            assert right < parent[0] or left > parent[1], (name, parent, left, right)
        info = MenuInfo(size=ct.sizeof(MenuInfo))
        assert USER32.GetMenuBarInfo(window, -4, 0, ct.byref(info))
        assert USER32.GetMenuItemCount(info.menu) == count, name
        for i in range(count):
            state = USER32.GetMenuState(ct.c_void_p(info.menu), i, 0x400)
            # For a submenu the high byte holds its item count, not MF_OWNERDRAW.
            assert state != -1 and (state & 0x10 or state & 0x100), (name, i, state)
            assert bool(state & 8) == (i in checked), (name, i, state)
            assert bool(state & 3) == (i in disabled), (name, i, state)
        # PrintWindow can sample an opening popup before its first paint.
        path = out / f"{theme}-{name}.png"
        for _ in range(6):
            time.sleep(.08)
            assert capture(window, path)
            with Image.open(path) as image:
                if len(image.getcolors(65536) or []) > 30:
                    return image.getpixel((6, 6))
        raise AssertionError(f"Empty popup: {name}")

    def open_root():
        assert USER32.PostMessageW(item(host, 190), 245, 0, 0)
        wait_until(popup, child)

    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        check_toolbars(child, host, editor, preview)
        colors = []
        for theme in (4, 8):
            settings = begin(child, host)
            select_theme(settings, theme)
            apply(child, settings, log, close=True)
            open_root()
            key(40)
            colors.append(snapshot("root", 5))
            root = bounds()
            key(39)
            snapshot("file", 12, disabled=(8,), parent=root)
            key(27)
            key(40)
            key(39)
            snapshot("edit", 11, parent=root)
            key(27)
            key(40)
            key(39)
            snapshot("view", 10, checked=(0, 2), parent=root)
            view = bounds()
            key(38)
            key(39)
            snapshot("sidebar", 4, checked=(1, 3), parent=view)
            for level in range(3):
                key(27)
                assert bool(popup()) == (level < 2)
            open_root()
            key(ord("V"))
            snapshot("mnemonic", 10, checked=(0, 2))
            key(13)
            wait_until(lambda: not popup(), child)
            wait_until(lambda: not USER32.IsWindowVisible(item(host, 300)), child)
            message(host, 273, 321)
            wait_until(lambda: USER32.IsWindowVisible(item(host, 300)), child)
        assert colors[0] != colors[1]
        open_root()
        key(ord("K"))
        dialog = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        wait_until(lambda: USER32.GetDlgItem(dialog, 12), child)
        USER32.PostMessageW(dialog, 273, 2, 0)
        wait_until(lambda: not USER32.IsWindow(dialog), child)
        assert USER32.PostMessageW(editor, 0x104, ord("H"), 1 << 29)
        wait_until(popup, child)
        snapshot("help", 4)
        key(27)
        # Alt+V opens the View menu directly at the button, with no root.
        assert USER32.PostMessageW(editor, 0x104, ord("V"), 1 << 29)
        wait_until(popup, child)
        time.sleep(.2)
        assert abs(bounds()[0] - box_of(item(host, 190))[0]) < 4, bounds()
        key(27)
        width = USER32.GetSystemMetrics(0)
        assert USER32.MoveWindow(host, width - 210, 36, 980, 640, True)
        open_root()
        key(40)
        edge = bounds()
        key(39)
        snapshot("edge", 12, disabled=(8,), parent=edge)
        assert 0 <= bounds()[0] < bounds()[1] < edge[0], (edge, bounds())
        message(host, 31)
        print("PASS menu themes, keyboard, commands, checked and disabled items")
    finally:
        close(child, host, out)


if __name__ == "__main__":
    exercise(*map(Path, sys.argv[1:]))
