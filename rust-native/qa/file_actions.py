"""Use an isolated profile and only synthetic documents for batch 10."""
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
import sys
import time

from PIL import Image
from capture_hwnd import capture
from round2 import command, event, message, spawn
from round2_dialogs import file_dialog
from round8_appearance import MenuInfo, item, set_text
from round10_workspace import close
from smoke import USER32, matching_window, wait_until


def exercise(exe, out):
    out.mkdir(parents=True)
    doc = out / "sample.md"
    png = out / "image.png"
    Image.new("RGB", (220, 140), "#123456").save(png)
    doc.write_bytes(("![图](image.png)\n\n" + "## 章节\n\n" * 80).encode())
    child, host, editor, preview, log = spawn(exe, out, doc)

    def dialog():
        return matching_window(child.pid, "#32770")

    def profile():
        path = out / "state/window.json"
        return json.loads(path.read_text("utf8")) if path.exists() else {}

    def key(k):
        assert USER32.PostMessageW(host, 256, k, 1)
        time.sleep(.06)

    def popup():
        return matching_window(child.pid, "#32768")

    try:
        wait_until(lambda: event(log, "graphic_resolved"), child)
        time.sleep(.4)
        command(host, 810)
        window = wait_until(dialog, child)
        field = wait_until(lambda: item(window, 100), child)
        set_text(field, "./素材/测试")
        time.sleep(.1)
        assert capture(window, out / "input.png")
        command(window, 1)
        wait_until(lambda: profile().get("image_dir") == "素材/测试", child)
        print("PASS relative folder dialog")
        point = w.POINT(108, 95)
        USER32.ClientToScreen(preview, ct.byref(point))
        for i, suffix in enumerate(("png", "png", "html")):
            assert USER32.PostMessageW(preview, 123, preview, (point.y << 16) | (point.x & 65535))
            win = wait_until(popup, child)
            time.sleep(.15)
            assert capture(win, out / "picture-menu.png")
            info = MenuInfo(size=ct.sizeof(MenuInfo))
            assert USER32.GetMenuBarInfo(win, -4, 0, ct.byref(info))
            for _ in range(7):
                if USER32.GetMenuState(ct.c_void_p(info.menu), 2 + i, 0x400) & 128:
                    break
                key(40)
            else:
                raise AssertionError("cannot select save command")
            assert capture(win, out / f"selected{i}.png")
            key(13)
            target = out / f"copy{i}.{suffix}"
            file_dialog(child, target)
            wait_until(target.exists, child)
            if i == 0:
                assert target.read_bytes() == png.read_bytes()
            elif i == 1:
                assert Image.open(target).size == (220, 140)
            else:
                assert "data:image/png;base64," in target.read_text()
            time.sleep(.1)
        print("PASS original, PNG, standalone HTML")
        assert USER32.PostMessageW(preview, 0x202, 0, (95 << 16) | 108)
        viewer = wait_until(lambda: matching_window(child.pid, "WimdPictureViewer"), child)
        wait_until(lambda: event(log, "picture_displayed"), child)
        canvas = item(viewer, 308)
        assert USER32.PostMessageW(canvas, 123, canvas, (point.y << 16) | (point.x & 65535))
        win = wait_until(popup, child)
        time.sleep(.15)
        info = MenuInfo(size=ct.sizeof(MenuInfo))
        assert USER32.GetMenuBarInfo(win, -4, 0, ct.byref(info))
        for _ in range(5):
            if USER32.GetMenuState(ct.c_void_p(info.menu), 2, 0x400) & 128:
                break
            assert USER32.PostMessageW(viewer, 256, 40, 1)
            time.sleep(.1)
        else:
            raise AssertionError("viewer save menu")
        assert capture(win, out / "viewer-menu.png")
        assert USER32.PostMessageW(viewer, 256, 13, 1)
        target = out / "viewer.html"
        file_dialog(child, target)
        wait_until(target.exists, child)
        assert target.read_bytes() == (out / "copy2.html").read_bytes()
        assert USER32.PostMessageW(viewer, 16, 0, 0)
        wait_until(lambda: not matching_window(child.pid, "WimdPictureViewer"), child)
        print("PASS viewer HTML matches preview")
        message(editor, 2400, 1)
        message(editor, 2024, 20)
        wait_until(lambda: event(log, "caret_preview_follow"), child)
        assert message(editor, 2152) == 0
        print("PASS caret follows without scrolling source")
        command(host, 812)
        wait_until(lambda: profile().get("auto_reload"), child)
        command(host, 814)
        wait_until(lambda: list(profile().get("file_reload", {}).values()) == [False], child)
        doc.write_bytes(b"external")
        message(host, 6, 1)
        command(wait_until(dialog, child), 7)
        wait_until(lambda: not dialog(), child)
        assert message(editor, 2006) > 8
        doc.write_bytes(b"external2")
        message(host, 6, 1)
        command(wait_until(dialog, child), 7)
        wait_until(lambda: not dialog(), child)
        command(host, 813)
        wait_until(lambda: not profile()["file_reload"], child)
        message(host, 6, 1)
        wait_until(lambda: message(editor, 2006) == 9, child)
        message(editor, 2160, 0, 1)
        message(editor, 2180)
        length = message(editor, 2006)
        assert length != 9
        doc.write_bytes(b"second external version")
        message(host, 6, 1)
        time.sleep(.6)
        assert message(editor, 2006) == length and not dialog()
        message(editor, 2176)
        print("PASS per-file prompt, inherit, clean reload, dirty protection")

        def tree_action(tree, row, action, label):
            time.sleep(.15)
            height = message(tree, 0x111C)
            pos = ((row * height + height // 2) << 16) | 72
            assert USER32.PostMessageW(tree, 0x204, 2, pos)
            assert USER32.PostMessageW(tree, 0x205, 0, pos)
            win = wait_until(popup, child)
            time.sleep(.1)
            info = MenuInfo(size=ct.sizeof(MenuInfo))
            assert USER32.GetMenuBarInfo(win, -4, 0, ct.byref(info))
            menu = ct.c_void_p(info.menu)
            count = USER32.GetMenuItemCount(menu)
            index = [USER32.GetMenuItemID(menu, n) for n in range(count)].index(action)
            for _ in range(count + 2):
                if USER32.GetMenuState(menu, index, 0x400) & 128:
                    break
                key(40)
            else:
                raise AssertionError(action)
            for _ in range(6):
                time.sleep(.08)
                assert capture(win, out / f"{label}.png")
                with Image.open(out / f"{label}.png") as shot:
                    if len(shot.getcolors(65536) or []) > 30:
                        break
            else:
                raise AssertionError(f"empty {label} menu")
            key(13)

        command(host, 151)
        tree_action(item(host, 155), 0, 12, "recent")
        wait_until(lambda: json.loads((out / "state/recent.json").read_text("utf8")) == [], child)
        assert doc.read_bytes() == b"second external version"
        folder = out / "sandbox"
        folder.mkdir()
        command(host, 107)
        file_dialog(child, folder, folder=True)
        tree = item(host, 154)
        wait_until(lambda: USER32.IsWindowVisible(tree), child)

        def name(value):
            prompt = wait_until(dialog, child)
            set_text(item(prompt, 100), value)
            command(prompt, 1)

        tree_action(tree, 5, 7, "root-blank")
        name("test")
        wait_until((folder / "test.md").exists, child)
        tree_action(tree, 1, 9, "rename")
        name("renamed.md")
        target = folder / "renamed.md"
        wait_until(target.exists, child)
        for answer in (7, 6):
            tree_action(tree, 1, 10, "delete")
            prompt = wait_until(dialog, child)
            assert capture(prompt, out / "confirm.png")
            command(prompt, answer)
            wait_until(lambda: not dialog(), child)
            if answer == 7:
                assert target.exists()
        wait_until(lambda: not target.exists(), child)
        tree_action(tree, 0, 8, "root")
        name("nested")
        wait_until((folder / "nested").is_dir, child)
        print("PASS recent record only, root blank, create, rename, cancel and confirm delete")
    finally:
        close(child, host, out)


if __name__ == "__main__":
    exercise(*map(Path, sys.argv[1:]))
