"""Exercise fast scrolling, formula loading, splitters and themed rails."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
from time import sleep

from PIL import Image

from round2 import event, message, spawn
from round4_render import preview_picture, repaint
from round10_workspace import close
from round12_navigation import shot
from smoke import USER32, records, wait_until


def point(x, y):
    return (x & 0xffff) | ((y & 0xffff) << 16)


def bounds(window):
    rect = w.RECT()
    assert USER32.GetWindowRect(window, ct.byref(rect))
    return rect


def drag(window, x, y, end_x, end_y):
    message(window, 0x0201, 1, point(x, y))
    message(window, 0x0200, 1, point(end_x, end_y))
    message(window, 0x0202, 0, point(end_x, end_y))


def split_pixels(host, split, path):
    shot(host, path)
    whole, rect = bounds(host), bounds(split)
    with Image.open(path) as image:
        x = (rect.left + rect.right) // 2 - whole.left
        return [image.getpixel((x, y)) for y in range(rect.top - whole.top, rect.bottom - whole.top)]


def check_splitter(host, split, out, name):
    # The old permanent central grip is gone. Exercise the full-height
    # highlight while captured and its release back to the empty gap.
    rect = bounds(split)
    xy = point((rect.right - rect.left) // 2, (rect.bottom - rect.top) // 2)
    message(split, 0x0201, 1, xy)
    try:
        active = split_pixels(host, split, out / f"{name}-active.png")
        ink = [i for i, color in enumerate(active) if color != active[0]]
        assert len(ink) > len(active) * .8
        assert abs(min(ink) + max(ink) + 1 - len(active)) <= 2
    finally:
        message(split, 0x0202, 0, xy)
    sleep(.2)
    idle = split_pixels(host, split, out / f"{name}.png")
    assert len(set(idle)) == 1
    if name.startswith("split-"):
        # WS_CLIPCHILDREN can erase both frame edges even if the splitter
        # itself is painted correctly. Check both sides after drag and resize.
        whole = bounds(host)
        x = (rect.left + rect.right) // 2 - whole.left
        y = (rect.top + rect.bottom) // 2 - whole.top
        radius = round(8 * USER32.GetDpiForWindow(split) / 96)
        with Image.open(out / f"{name}.png") as image:
            for direction in (-1, 1):
                assert any(image.getpixel((x + direction * dx, y)) != idle[0]
                           for dx in range(1, radius + 1)), name


def exercise(exe, out):
    source = out / "公式与滚动.md"
    image = out / "图.png"
    Image.new("RGB", (200, 90), (24, 167, 98)).save(image)
    sample = (
        "$$\ng_{k,\\mathrm{opt}}\n=\n\\frac{\\mathbb{E}[d_ku_k^*]}\n"
        "{\\mathbb{E}[|u_k|^2]}\n$$\n\n"
        "![绿色示例](图.png)\n\n$$x_{19}^2$$\n\n"
    )
    source.write_text("# 开始\n\n" + "用于快速滚动的段落。\n\n" * 119 + sample
                      + "尾部段落。\n\n" * 180, encoding="utf-8")
    original = source.read_bytes()
    child, host, editor, preview, log = spawn(exe, out, source)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        # A single wheel burst skips beyond both previous prefetch margins.
        message(preview, 0x020A, (-5100 & 0xffff) << 16)
        wait_until(lambda: event(log, "preview_scroll_mapped", lambda row: 100 <= row["details"]["row"] <= 120), child)
        repaint(preview)
        wait_until(lambda: event(log, "preview_assets_pending", lambda row: row["details"]["count"] > 0), child)
        wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] == 3), child)
        repaint(preview)
        picture = preview_picture(host, preview, out / "formula-rendered.png")
        assert (24, 167, 98) in {color for _, color in picture.getcolors(picture.width * picture.height)}
        resolved = [row for row in records(log) if row["stage"] == "graphic_resolved"]
        assert sum(row["details"]["kind"] == "math" and row["details"]["result"] is None
                   for row in resolved) == 2
        message(preview, 0x020A, (5100 & 0xffff) << 16)
        message(preview, 0x020A, (-5100 & 0xffff) << 16)
        repaint(preview)
        assert len([row for row in records(log) if row["stage"] == "graphic_resolved"]) == len(resolved)

        preview_rail = USER32.GetDlgItem(host, 186)
        editor_rail = USER32.GetDlgItem(host, 185)
        assert USER32.IsWindowVisible(preview_rail) and USER32.IsWindowVisible(editor_rail)
        message(preview_rail, 0x0100, 0x24)  # Home
        rail = bounds(preview_rail)
        drag(preview_rail, 5, 9, 5, (rail.bottom - rail.top) // 2)
        wait_until(lambda: message(editor, 2152) > 200, child)
        message(editor_rail, 0x0100, 0x24)
        wait_until(lambda: message(editor, 2152) == 0, child)

        split = USER32.FindWindowExW(host, None, "WimdNativeSplitter", "分隔条")
        check_splitter(host, split, out, "split-initial")
        area = bounds(split)
        y = (area.bottom - area.top) // 2
        drag(split, 4, y, 65, y)
        assert bounds(split).left > area.left
        check_splitter(host, split, out, "split-released")
        assert USER32.MoveWindow(host, 48, 48, 1110, 820, True)
        check_splitter(host, split, out, "split-resized")

        side = USER32.GetDlgItem(host, 158)
        check_splitter(host, side, out, "sidebar-split")
        left = bounds(side).left
        drag(side, 3, 45, 79, 45)
        assert bounds(side).left >= left + 65
        check_splitter(host, side, out, "sidebar-released")
        shot(host, out / "wider-sidebar.png")
        recent = USER32.GetDlgItem(host, 155)
        whole, tree = bounds(host), bounds(recent)
        color_point = (tree.left - whole.left + 174, tree.top - whole.top + 15)
        message(recent, 0x0200, 0, point(65, 15))
        sleep(0.15)
        shot(host, out / "sidebar-hover.png")
        with Image.open(out / "wider-sidebar.png") as before, Image.open(out / "sidebar-hover.png") as hovered:
            assert before.getpixel(color_point) != hovered.getpixel(color_point)
        message(recent, 0x02A3, 0, 0)
        assert source.read_bytes() == original and not message(editor, 2159)
    finally:
        close(child, host, out)

    saved = json.loads((out / "state" / "window.json").read_text(encoding="utf-8"))
    assert saved["sidebar_width"] >= 297
    child, host, _, _, log = spawn(exe, out, source, label="restart")
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        side = USER32.GetDlgItem(host, 158)
        dpi = USER32.GetDpiForWindow(host)
        assert abs((bounds(side).left - bounds(host).left) * 96 / dpi - saved["sidebar_width"]) < 12
    finally:
        close(child, host, out)
    return {"standalone_multiline_formula": True, "pending_placeholder_and_warm_revisit": True,
            "image_and_math_both_rendered": True, "preview_thumb_and_editor_keyboard": True,
            "splitter_centered_and_released": True, "sidebar_drag_and_restart": True,
            "whole_row_hover_fade": True}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    evidence = exercise(args.exe.resolve(), out)
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
