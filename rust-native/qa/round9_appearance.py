"""Verify the native theme cards, window surfaces and the two private fonts."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from capture_hwnd import capture
from round2 import command, event, message, spawn, terminal
from round4_render import preview_picture, repaint
from round8_appearance import apply, begin, colors, item, paint_evidence, set_text
from smoke import USER32, matching_window, wait_until


THEMES = [
    ("system", "跟随 Windows", None, None),
    ("light", "明亮", 0xFAFBFD, 0xE9EEF6),
    ("dark", "深色", 0x1B212E, 0x2B3448),
    ("warm", "暖色护眼", 0xFFF9EF, 0xEFE2D0),
    ("rose", "樱雾粉", 0xFFFAFB, 0xF4E9EE),
    ("sage", "青苔", 0xFAFCF9, 0xE5EDE4),
    ("mist", "雾屿蓝", 0xFAFCFE, 0xE5ECF4),
    ("lilac", "鸢尾紫", 0xFCFAFF, 0xECE5F4),
    ("midnight", "墨海", 0x1B2C38, 0x243947),
]

USER32.FindWindowExW.restype = w.HWND
USER32.GetWindowTextW.argtypes = (w.HWND, w.LPWSTR, ct.c_int)
USER32.GetDC.argtypes = (w.HWND,)
USER32.GetDC.restype = w.HDC
USER32.ReleaseDC.argtypes = (w.HWND, w.HDC)
GDI = ct.WinDLL("gdi32", use_last_error=True)
GDI.CreateFontW.argtypes = (ct.c_int,) * 5 + (w.DWORD,) * 8 + (w.LPCWSTR,)
GDI.CreateFontW.restype = w.HFONT
GDI.GetTextFaceW.argtypes = (w.HDC, ct.c_int, w.LPWSTR)
GDI.SelectObject.argtypes = (w.HDC, w.HGDIOBJ)
GDI.SelectObject.restype = w.HGDIOBJ
GDI.DeleteObject.argtypes = (w.HGDIOBJ,)


def text(handle):
    buffer = ct.create_unicode_buffer(256)
    message(handle, 0x000D, len(buffer), ct.addressof(buffer))
    return buffer.value


def rgb(value):
    return tuple(value.to_bytes(3, "big"))


def gdi_family(name):
    # Called in the QA process, outside the editor's process-private resource set.
    dc = USER32.GetDC(None)
    font = GDI.CreateFontW(-18, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, name)
    assert dc and font
    prior = GDI.SelectObject(dc, font)
    try:
        value = ct.create_unicode_buffer(128)
        assert GDI.GetTextFaceW(dc, len(value), value)
        return value.value
    finally:
        GDI.SelectObject(dc, prior)
        GDI.DeleteObject(font)
        USER32.ReleaseDC(None, dc)


def filter_font(window, field, query, label):
    combo = item(window, field)
    edit = USER32.FindWindowExW(combo, None, "Edit", None)
    assert edit
    set_text(edit, query)
    message(window, 0x0111, (5 << 16) | field, combo)  # CBN_EDITCHANGE
    count = message(combo, 0x0146)  # CB_GETCOUNT
    assert 0 < count <= 10, (query, count)
    choice = ct.create_unicode_buffer(label)
    result = message(combo, 0x0158, (1 << (ct.sizeof(ct.c_size_t) * 8)) - 1, ct.addressof(choice))
    assert result < count, (query, label, count)
    message(combo, 0x014F, 0)  # CB_SHOWDROPDOWN
    message(combo, 0x014E, result)
    assert message(combo, 0x0147) == result, (query, "selection did not stick")


def palette_screens(exe, output):
    source = output / "工作笔记.md"
    source.write_text(
        "# 项目工作笔记\n\n"
        "先阅读[交付检查](#交付检查)，再运行 `cargo test`。\n\n"
        "> 一份文档，从需求到验收。\n\n"
        "## 开发进度\n\n"
        "| 模块 | 当前状态 |\n| --- | --- |\n| 原生界面 | 已接入 |\n| Markdown | 持续验证 |\n\n"
        "```rust\nfn main() {\n    println!(\"你好，Windows\");\n}\n```\n\n"
        "## 交付检查\n\n- [x] 中文正文和链接\n- [ ] 跨显示器检查\n", encoding="utf-8")
    original = source.read_bytes()
    child, host, editor, preview, log = spawn(exe, output, source)
    runs = {}
    try:
        wait_until(lambda: event(log,"appearance_loaded"), child)
        wait_until(lambda: event(log,"preview_first_draw",lambda row: row["details"]["blocks_drawn"] >= 7), child)
        command(host,152)
        settings = begin(child,host)
        assert [text(item(settings,450+i)) for i in range(9)] == [theme[1] for theme in THEMES]
        before = message(editor, 2006)
        message(editor,2160,8,3)
        selection = (message(editor,2009),message(editor,2008),message(editor,2152))
        for index,(name,_,paper,code) in enumerate(THEMES):
            if USER32.GetDlgItem(settings,430):
                message(settings,0x0111,430)
            command(settings,450+index)
            applied = apply(child,settings,log)
            stored = json.loads((output/"state"/"appearance.json").read_text(encoding="utf-8"))
            assert stored["theme"] == name, stored
            if index == 0:
                continue
            assert applied["palette"] == name, applied
            if applied["palette_changed"]:
                draw = paint_evidence(log,child,applied["operation"])
                assert draw["reason"] == "palette" and draw["layouts_built"] == 0 and draw["layout_hits"] > 0, draw
            repaint(preview)
            picture = preview_picture(host,preview,output/f"{name}.png")
            assert {rgb(paper),rgb(code)} <= colors(picture), (name,paper,code)
            runs[name] = True
        assert capture(settings,output/"theme-cards.png")
        assert (message(editor,2009),message(editor,2008),message(editor,2152)) == selection
        assert message(editor,2006) == before and source.read_bytes() == original

        # Actual settings-dialog search honors both a Chinese label and an English alias.
        foreign = {label:gdi_family(label) != label for label in ("LXGW WenKai","JetBrains Mono")}
        pairs = [
            ("wimd:lxgw-wenkai","wenkai","霞鹜文楷（内置）",
             "wimd:jetbrains-mono","JetBrains","JetBrains Mono（内置）"),
            ("wimd:jetbrains-mono","JetBrains","JetBrains Mono（内置）",
             "wimd:lxgw-wenkai","霞鹜","霞鹜文楷（内置）"),
        ]
        pixels = []
        if USER32.GetDlgItem(settings,431):
            message(settings,0x0111,431)
        for index,(editor_id,editor_query,editor_label,preview_id,preview_query,preview_label) in enumerate(pairs):
            filter_font(settings,402,editor_query,editor_label)
            filter_font(settings,403,preview_query,preview_label)
            set_text(item(settings,404),"14")
            set_text(item(settings,405),"14")
            try:
                values = apply(child,settings,log)
            except TimeoutError:
                capture(settings,output/"font-selection-failed.png")
                print(text(item(settings,406)))
                raise
            assert values["editor_font_changed"] and values["preview_font_changed"]
            draw = paint_evidence(log,child,values["operation"])
            assert draw["reason"] == "font" and draw["layouts_built"] > 0
            assert message(editor,2631) == 0  # GDI renders app-local fonts in the editor.
            assert message(editor,2485,32) == 14
            assert not event(log,"appearance_editor_font_failed") and not event(log,"appearance_preview_font_failed")
            persisted = json.loads((output/"state"/"appearance.json").read_text(encoding="utf-8"))
            assert persisted["editor"]["family"] == editor_id and persisted["preview"]["family"] == preview_id
            repaint(editor)
            repaint(preview)
            left = preview_picture(host,editor,output/f"private-font-{index+1}.png")
            right = preview_picture(host,preview,output/f"private-preview-{index+1}.png")
            pixels.append((left.tobytes(),right.tobytes()))
        assert pixels[0][0] != pixels[1][0] and pixels[0][1] != pixels[1][1]

        command(settings,2)
        wait_until(lambda: not matching_window(child.pid,"WimdAppearance"),child)
        # The narrow host exposes a clear, reachable mode switch and Appearance button.
        assert USER32.MoveWindow(host, 35, 35, 610, 680, True)
        wait_until(lambda: USER32.IsWindowVisible(item(host,124)),child)
        assert USER32.IsWindowVisible(item(host,129))
        assert capture(host,output/"narrow-editor.png")
        command(host,125)
        wait_until(lambda: USER32.IsWindowVisible(preview),child)
        assert capture(host,output/"narrow-preview.png")
    finally:
        USER32.PostMessageW(host,0x0010,0,0)
        assert terminal(child,output) == 0

    child,host,editor,preview,log = spawn(exe,output,source,label="restart")
    try:
        applied = wait_until(lambda: event(log,"appearance_applied",lambda row: row["details"]["cause"] == "startup"),child)
        assert applied["details"]["palette"] == "midnight"
        wait_until(lambda: message(editor,2631) == 0 and message(editor,2485,32) == 14,child)
        if not USER32.IsWindowVisible(preview):
            command(host,125)
        wait_until(lambda: event(log,"preview_first_draw"),child)
        assert not event(log,"appearance_editor_font_failed") and not event(log,"appearance_preview_font_failed")
    finally:
        USER32.PostMessageW(host,0x0010,0,0)
        assert terminal(child,output) == 0
    return {"theme_cards":len(THEMES),"palettes_with_distinct_code_backgrounds":runs,
            "private_fonts_absent_from_system":foreign,"both_font_panes_changed_rendered_pixels":True,
            "chinese_and_english_font_filter":True,"narrow_modes":True,"settings_restored_after_restart":True}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe",type=Path)
    parser.add_argument("output",type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True,exist_ok=False)
    evidence = palette_screens(args.exe.resolve(),output)
    (output/"evidence.json").write_text(json.dumps(evidence,indent=2),encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
