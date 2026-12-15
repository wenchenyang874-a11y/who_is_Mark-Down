"""Check appearance through the native settings window and real preview pixels."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from PIL import Image

from capture_hwnd import capture
from round2 import command, event, message, spawn, terminal
from round4_render import preview_picture, repaint
from round7_viewer import find_color, screen_point
from smoke import USER32, matching_window, records, wait_until

APPEARANCE = "WimdAppearance"
USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND
USER32.IsWindowEnabled.argtypes = (w.HWND,)


class MenuInfo(ct.Structure):
    _fields_ = [("size", w.DWORD), ("area", w.RECT), ("menu", w.HMENU),
                ("submenu", w.HWND), ("flags", w.BOOL)]


USER32.GetMenuBarInfo.argtypes = (w.HWND, w.LONG, w.LONG, ct.POINTER(MenuInfo))
USER32.GetMenuStringW.argtypes = (w.HMENU, w.UINT, w.LPWSTR, ct.c_int, w.UINT)
USER32.GetMenuItemCount.argtypes = (w.HMENU,)


def item(window, id):
    control = USER32.GetDlgItem(window, id)
    assert control, id
    return control


def set_text(window, value):
    buffer = ct.create_unicode_buffer(value)
    message(window, 0x000C, 0, ct.addressof(buffer))


def begin(child, host):
    command(host, 129)
    def visible():
        window = matching_window(child.pid, APPEARANCE)
        return window if window and USER32.IsWindowVisible(window) else None
    return wait_until(visible, child)


def select_theme(window, index):
    combo = USER32.GetDlgItem(window, 401)
    if combo:
        message(combo, 0x014E, index)
    else:
        if USER32.GetDlgItem(window, 430):
            message(window, 0x0111, 430)
        message(window, 0x0111, 450 + index)


def apply(child, settings, log, close=False):
    previous = len([row for row in records(log) if row["stage"] == "appearance_applied"])
    command(settings, 1 if close else 407)
    def applied():
        found = [row for row in records(log) if row["stage"] == "appearance_applied"]
        return found[-1] if len(found) > previous else None
    row = wait_until(applied, child)
    if close:
        wait_until(lambda: not matching_window(child.pid, APPEARANCE), child)
    else:
        wait_until(lambda: USER32.IsWindowEnabled(item(settings, 407)), child)
    return row["details"]


def paint_evidence(log, child, operation):
    return wait_until(lambda: event(log, "appearance_preview_drawn",
                      lambda row: row["details"]["operation"] == operation), child)["details"]


def colors(picture):
    return {color for _, color in picture.getcolors(picture.width * picture.height)}


def choose_editor_font(settings):
    if USER32.GetDlgItem(settings, 431):
        message(settings, 0x0111, 431)
    faces = item(settings, 402)
    name = ct.create_unicode_buffer("Lucida Console")
    found = message(faces, 0x014D, (1 << (8 * ct.sizeof(ct.c_size_t))) - 1, ct.addressof(name))
    assert found < 4096, "Lucida Console was unavailable in the native font list"


def picture_menu(child, host, preview, screenshot, log):
    picture = preview_picture(host, preview, screenshot)
    point = find_color(picture, (12, 145, 121))
    assert USER32.PostMessageW(preview, 0x007B, preview, screen_point(preview, point))
    menu = wait_until(lambda: matching_window(child.pid, "#32768"), child)
    try:
        info = MenuInfo(size=ct.sizeof(MenuInfo))
        assert USER32.GetMenuBarInfo(menu, -4, 0, ct.byref(info))
        labels = []
        for index in range(USER32.GetMenuItemCount(info.menu)):
            value = ct.create_unicode_buffer(64)
            assert USER32.GetMenuStringW(info.menu, index, value, len(value), 0x0400)
            labels.append(value.value)
        assert labels == ["查看图片", "复制图片", "打开链接"], labels
        # Hold the system clipboard open so this probe never overwrites the user's contents.
        if not USER32.OpenClipboard(None):
            return {"busy_clipboard_test": "unavailable", "open_clipboard_error": ct.get_last_error()}
        try:
            sequence = USER32.GetClipboardSequenceNumber()
            for key in (0x28, 0x28, 0x0D):
                assert USER32.PostMessageW(host, 0x0100, key, 1)
            copied = wait_until(lambda: event(log, "picture_copy_finished"), child)["details"]
            assert copied["result"] == "clipboard" and copied["hresult"] is not None, copied
            assert USER32.GetClipboardSequenceNumber() == sequence
            return {"busy_clipboard_test": "passed"}
        finally:
            assert USER32.CloseClipboard()
    finally:
        if matching_window(child.pid, "#32768"):
            message(host, 0x001F)
            wait_until(lambda: not matching_window(child.pid, "#32768"), child)


def exercise(exe, output):
    fixture = output / "主题样例.md"
    fixture.write_text("# 中文 Markdown\n\n行内 `代码` 与[页内链接](#中文-markdown)。\n\n"
                       "```rust\nfn main() { let title = \"中文\"; }\n```\n\n"
                       "[![青色示例图](sample.png)](#中文-markdown)\n", encoding="utf-8")
    original = fixture.read_bytes()
    Image.new("RGB", (105, 42), (12, 145, 121)).save(output / "sample.png")
    child, host, editor, preview, log = spawn(exe, output, fixture)
    try:
        wait_until(lambda: event(log, "appearance_applied", lambda row: row["details"]["cause"] == "startup"), child)
        wait_until(lambda: event(log, "preview_graphics_drawn"), child)
        clipboard = picture_menu(child, host, preview, output / "picture-preview.png", log)
        settings = begin(child, host)
        select_theme(settings, 1)
        light = apply(child, settings, log)
        repaint(preview)
        palette = colors(preview_picture(host, preview, output / "light.png"))
        assert {(250, 251, 253), (233, 238, 246)} <= palette, light
        message(editor, 2160, 16, 3)
        selection = (message(editor, 2009), message(editor, 2008))
        first = message(editor, 2152)
        revision = event(log, "preview_first_draw")["details"]["revision"]

        select_theme(settings, 2)
        dark = apply(child, settings, log)
        result = paint_evidence(log, child, dark["operation"])
        assert dark["palette"] == "dark" and result["reason"] == "palette"
        assert result["layouts_built"] == 0 and result["layout_hits"] > 0, result
        assert {(27, 33, 46), (43, 52, 72)} <= colors(preview_picture(host, preview, output / "dark.png"))

        message(settings, 0x0111, 431)
        mono = ct.create_unicode_buffer("JetBrains Mono")
        index = message(item(settings, 425), 0x014D, (1 << (8 * ct.sizeof(ct.c_size_t))) - 1,
                        ct.addressof(mono))
        assert index < 4096
        set_text(item(settings, 426), "15")
        code = apply(child, settings, log)
        assert not code["editor_font_changed"] and code["preview_font_changed"]
        assert paint_evidence(log, child, code["operation"])["layouts_built"] > 0
        choose_editor_font(settings)
        set_text(item(settings, 404), "16")
        set_text(item(settings, 405), "20")
        font = apply(child, settings, log)
        draw = paint_evidence(log, child, font["operation"])
        assert font["editor_font_changed"] and font["preview_font_changed"]
        assert draw["reason"] == "font" and draw["layouts_built"] > 0, draw
        assert message(editor, 2485, 32) == 16
        assert (message(editor, 2009), message(editor, 2008)) == selection
        assert message(editor, 2152) == first
        assert event(log, "preview_first_draw")["details"]["revision"] == revision
        assert capture(settings, output / "settings.png")
        assert capture(host, output / "dark-large-type.png")

        profile = output / "state" / "appearance.json"
        stored = json.loads(profile.read_text(encoding="utf-8"))
        assert stored["theme"] == "dark" and stored["editor"] == {"family": "Lucida Console", "points": 16}, stored
        assert stored["preview"] == {"family": "Microsoft YaHei UI", "points": 20}
        assert stored["code"] == {"family": "wimd:jetbrains-mono", "points": 15}
        select_theme(settings, 1)
        set_text(item(settings, 404), "99")
        command(settings, 407)
        status = item(settings, 406)
        buffer = ct.create_unicode_buffer(128)
        wait_until(lambda: message(status, 0x000D, len(buffer), ct.addressof(buffer)) and "48" in buffer.value, child)
        command(settings, 2)
        wait_until(lambda: not matching_window(child.pid, APPEARANCE), child)
        assert json.loads(profile.read_text(encoding="utf-8")) == stored
        assert fixture.read_bytes() == original and not message(editor, 2159)
    finally:
        if dialog := matching_window(child.pid, "#32770"):
            command(dialog, 2)
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, output) == 0

    child, host, editor, _, log = spawn(exe, output, fixture, label="restart")
    try:
        startup = wait_until(lambda: event(log, "appearance_applied", lambda row: row["details"]["cause"] == "startup"), child)
        assert startup["details"]["palette"] == "dark"
        wait_until(lambda: message(editor, 2485, 32) == 16, child)
        settings = begin(child, host)
        select_theme(settings, 0)
        apply(child, settings, log, close=True)
        assert json.loads((output / "state" / "appearance.json").read_text(encoding="utf-8"))["theme"] == "system"
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, output) == 0
    return {"light_and_dark_code_backgrounds": True, "theme_reused_layouts": result["layout_hits"],
            "font_rebuilt_layouts": draw["layouts_built"], "native_font_picker_and_independent_sizes": True,
            "selection_and_source_preserved": True, "invalid_size_cancel_and_restart": True,
            "save_closes_and_system_preference_persists": True, "linked_picture_menu_has_copy": True, **clipboard}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    evidence = exercise(args.exe.resolve(), output)
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
