"""Drive the revised native workspace, all five private fonts and managed backgrounds."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from PIL import Image, ImageDraw

from capture_hwnd import capture
from round2 import command, event, message, spawn, terminal
from round2_dialogs import file_dialog
from round4_render import preview_picture, repaint
from round8_appearance import MenuInfo, apply, begin, item, paint_evidence, select_theme, set_text
from round9_appearance import filter_font, gdi_family, text
from smoke import USER32, matching_window, wait_until


FONTS = [
    ("wimd:lxgw-wenkai", "LXGW WenKai", "霞鹜文楷（内置）", "wenkai"),
    ("wimd:lxgw-wenkai-mono", "LXGW WenKai Mono", "霞鹜文楷等宽（内置）", "wenkai mono"),
    ("wimd:lxgw-marker-gothic", "LXGW Marker Gothic", "霞鹜漫黑（内置）", "漫黑"),
    ("wimd:jetbrains-mono", "JetBrains Mono", "JetBrains Mono（内置）", "jetbrains"),
    ("wimd:fira-code", "Fira Code", "Fira Code（内置）", "fira"),
]


def close(child, host, output):
    if matching_window(child.pid, "#32768"):
        message(host, 0x001F)
    if dialog := matching_window(child.pid, "#32770"):
        command(dialog, 2)
    USER32.PostMessageW(host, 0x0010, 0, 0)
    assert terminal(child, output) == 0


def menu_strings(child, host):
    menu = wait_until(lambda: matching_window(child.pid, "#32768"), child)
    info = MenuInfo(size=ct.sizeof(MenuInfo))
    try:
        assert USER32.GetMenuBarInfo(menu, -4, 0, ct.byref(info))
        labels = []
        for index in range(USER32.GetMenuItemCount(info.menu)):
            label = ct.create_unicode_buffer(128)
            USER32.GetMenuStringW(info.menu, index, label, len(label), 0x0400)
            labels.append(label.value)
        return labels
    finally:
        message(host, 0x001F)
        wait_until(lambda: not matching_window(child.pid, "#32768"), child)


def fixture(output):
    document = output / "产品工作笔记.md"
    document.write_text(
        "# 产品工作笔记\n\n"
        "先完成界面评审，再核对[交付清单](#交付清单)。\n\n"
        "> 用一篇文档跟踪设计、开发与验收。\n\n"
        "## 本周进度\n\n"
        "| 工作 | 状态 |\n| --- | --- |\n| 原生命令栏 | 已接入 |\n| 字体与主题 | 已对齐 |\n\n"
        "```rust\nfn main() {\n    println!(\"你好，WIMD\");\n}\n```\n\n"
        "## 交付清单\n\n- [x] 核对显示和保存\n- [ ] 检查高 DPI 屏幕\n", encoding="utf-8")
    image = Image.new("RGB", (720, 500))
    draw = ImageDraw.Draw(image)
    for y in range(image.height):
        draw.line((0, y, image.width, y), fill=(159 + 72*y//500, 205 + 10*y//500, 246 - 40*y//500))
    draw.ellipse((440, -120, 840, 290), fill=(203, 196, 239))
    draw.ellipse((-120, 260, 350, 700), fill=(174, 217, 218))
    background = output / "本地背景样本.png"
    image.save(background)
    return document, background


def profile(output):
    return json.loads((output / "state" / "appearance.json").read_text(encoding="utf-8"))


def check_toolbars(child, host, editor, preview):
    assert all(USER32.IsWindowVisible(item(host,id)) for id in (190,102,103,170,121,129))
    assert USER32.PostMessageW(item(host,190),0x00F5,0,0)
    assert [label.split("(&")[0] for label in menu_strings(child,host)] == ["文件","编辑","视图","快捷键设置","帮助"]
    # The message is sent only to this app's child, with the real Alt context bit.
    assert USER32.PostMessageW(editor,0x0104,0x56,1 << 29)
    assert any("仅预览" in label for label in menu_strings(child,host))
    command(host,125)
    wait_until(lambda: USER32.IsWindowVisible(preview) and not USER32.IsWindowVisible(editor),child)
    command(host,121)
    wait_until(lambda: USER32.IsWindowVisible(editor) and USER32.IsWindowVisible(preview),child)


def exercise(exe, output):
    source, picture = fixture(output)
    original = source.read_bytes()
    picture_bytes = picture.read_bytes()
    child, host, editor, preview, log = spawn(exe, output, source)
    rendering = {}
    try:
        wait_until(lambda: event(log,"appearance_loaded"),child)
        wait_until(lambda: event(log,"preview_first_draw"),child)
        check_toolbars(child,host,editor,preview)
        command(host,152)
        settings = begin(child,host)
        for index,name in [(1,"light"),(8,"midnight")]:
            select_theme(settings,index)
            assert apply(child,settings,log)["palette"] == name
            repaint(preview)
            assert capture(host,output/f"workspace-{name}.png")
        assert capture(settings,output/"settings-themes.png")
        command(settings,431)
        wait_until(lambda: USER32.IsWindowVisible(item(settings,402)),child)
        assert not USER32.IsWindowVisible(item(settings,450))
        inherited = {family:gdi_family(family) == family for _,family,_,_ in FONTS}
        set_text(item(settings,404),"13")
        set_text(item(settings,405),"14")
        for index,(id,_,label,query) in enumerate(FONTS):
            preview_id,_,preview_label,preview_query = FONTS[(index+1)%len(FONTS)]
            filter_font(settings,402,query,label)
            filter_font(settings,403,preview_query,preview_label)
            applied = apply(child,settings,log)
            framed = paint_evidence(log,child,applied["operation"])
            assert framed["reason"] == "font" and framed["layouts_built"] > 0
            assert message(editor,2631) == 0
            assert profile(output)["editor"]["family"] == id and profile(output)["preview"]["family"] == preview_id
            rendering[id] = preview_id
        assert not event(log,"appearance_editor_font_failed") and not event(log,"appearance_preview_font_failed")
        assert capture(settings,output/"settings-fonts.png")
        assert capture(host,output/"workspace-bundled-fonts.png")

        select_theme(settings,1)
        apply(child,settings,log)
        command(settings,432)
        wait_until(lambda: USER32.IsWindowVisible(item(settings,417)),child)
        no_background = preview_picture(host,preview,output/"before-background.png").tobytes()
        command(settings,417)
        file_dialog(child,picture)
        set_text(item(settings,419),"100")
        applied = apply(child,settings,log)
        frame = paint_evidence(log,child,applied["operation"])
        assert frame["reason"] == "background" and frame["background_drawn"] and frame["layouts_built"] == 0
        repaint(preview)
        assert preview_picture(host,preview,output/"workspace-background.png").tobytes() != no_background
        assert capture(settings,output/"settings-background.png")
        stored = profile(output)["background"]
        copy = output / "state" / stored["asset"]
        assert copy.read_bytes() == picture_bytes
        picture.rename(picture.with_name("已移走的原图.png"))

        bad = output / "无法解码.png"
        bad.write_text("invalid",encoding="ascii")
        command(settings,417)
        file_dialog(child,bad)
        command(settings,407)
        fault = wait_until(lambda:event(log,"appearance_save_failed"),child)
        assert fault["details"]["phase"] == "background_decode"
        assert profile(output)["background"] == stored and copy.read_bytes() == picture_bytes
        assert list((output/"state").glob("background-*.asset")) == [copy]
        command(settings,2)
        wait_until(lambda:not matching_window(child.pid,"WimdAppearance"),child)
        assert source.read_bytes() == original
    finally:
        close(child,host,output)

    child,host,editor,preview,log = spawn(exe,output,source,label="restart")
    try:
        wait_until(lambda:event(log,"appearance_preview_drawn",lambda row:row["details"]["background_drawn"]),child)
        assert copy.exists()
        settings = begin(child,host)
        command(settings,432)
        wait_until(lambda: USER32.IsWindowVisible(item(settings,419)),child)
        assert text(item(settings,419)) == "100"
        set_text(item(settings,419),"0")
        applied = apply(child,settings,log)
        assert not paint_evidence(log,child,applied["operation"])["background_drawn"] and copy.exists()
        command(settings,418)
        apply(child,settings,log,close=True)
        assert profile(output)["background"]["asset"] is None and not copy.exists()
    finally:
        close(child,host,output)
    return {"native_toolbar_and_menu_shortcut":True,"five_bundled_fonts":rendering,
            "already_system_installed":inherited,"background_import_failure_preserves_previous":True,
            "background_restored_without_source_then_hidden_and_removed":True}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe",type=Path)
    parser.add_argument("output",type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True,exist_ok=False)
    evidence = exercise(args.exe.resolve(),output)
    (output/"evidence.json").write_text(json.dumps(evidence,indent=2),encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
