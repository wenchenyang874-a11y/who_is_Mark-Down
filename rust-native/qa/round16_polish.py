"""Verify native toolbar, appearance fields and Markdown controls."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
from time import monotonic, sleep

from PIL import Image, ImageChops

from capture_hwnd import capture
from round2 import command, event, message, spawn
from round4_render import light_code_rail, preview_margin, preview_picture, repaint
from round8_appearance import item, set_text
from round9_appearance import filter_font, text
from round10_workspace import close
from round12_navigation import top_child
from round13_scroll import bounds, drag, point
from round14_polish import crop
from smoke import USER32, matching_window, wait_until


USER32.IsZoomed.argtypes = (w.HWND,)
USER32.IsZoomed.restype = w.BOOL
USER32.GetCursorPos.argtypes = (ct.POINTER(w.POINT),)
USER32.SetCursorPos.argtypes = (ct.c_int, ct.c_int)
USER32.SetWindowPos.argtypes = (w.HWND, w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.UINT)
USER32.WindowFromPoint.argtypes = (w.POINT,)
USER32.WindowFromPoint.restype = w.HWND


def pane_label(host, label, path):
    assert capture(host, path)
    outer, control = bounds(host), bounds(label)
    with Image.open(path) as image:
        section = image.crop((control.left - outer.left, control.top - outer.top,
                              control.right - outer.left, control.bottom - outer.top))
    assert any(max(pixel) < 180 for pixel in section.getdata())
    return section


def move_pointer(host, preview, x, y, child):
    def hovered():
        pane = bounds(preview)
        cursor = w.POINT(pane.left + x, pane.top + y)
        return (USER32.WindowFromPoint(cursor) == preview
                and USER32.SetCursorPos(cursor.x, cursor.y))

    assert USER32.SetWindowPos(host, -1, 0, 0, 0, 0, 0x13)
    USER32.SetForegroundWindow(host)
    if hovered():
        return
    window = bounds(host)
    spare_width = max(0, USER32.GetSystemMetrics(0) - (window.right - window.left))
    spare_height = max(0, USER32.GetSystemMetrics(1) - (window.bottom - window.top))
    for new_x, new_y in [(spare_width // 2, spare_height // 2), (spare_width, spare_height), (0, 0)]:
        assert USER32.SetWindowPos(host, -1, new_x, new_y, 0, 0, 0x11)
        try:
            wait_until(hovered, child, deadline=0.8)
            return
        except TimeoutError:
            continue
    raise AssertionError("The probe is covered by another window at the copy button")


def appearance(exe, out):
    out.mkdir()
    fixture = out / "测试目录.md"
    fixture.write_text("# 第一章\n\n## 一节\n\n测试正文。\n", encoding="utf-8")
    child, host, _, preview, log = spawn(exe, out, fixture)
    try:
        wait_until(lambda: event(log, "input_message_loop_ready"), child)
        command(host, 125)
        appearance_button, preview_tab = item(host, 129), item(host, 125)
        for action, zoomed in [(0xF030, True), (0xF120, False), (0xF030, True)]:
            message(host, 0x0112, action)
            wait_until(lambda: bool(USER32.IsZoomed(host)) == zoomed, child)
            assert bounds(preview_tab).right < bounds(appearance_button).left
            assert bounds(appearance_button).bottom < bounds(preview).top
            assert top_child(host, appearance_button) == appearance_button
        assert capture(host, out / "maximized.png")
        command(host, 152)  # Outline
        rail = item(host, 158)
        label = wait_until(lambda: USER32.FindWindowExW(host, None, "Static", "预览"), child)
        left = bounds(label).left
        before = pane_label(host, label, out / "pane-heading-before.png")
        drag(rail, 3, 190, 78, 190)
        wait_until(lambda: bounds(label).left > left, child)
        after = pane_label(host, label, out / "pane-heading-after.png")
        assert not ImageChops.difference(before, after).getbbox()
        message(appearance_button, 0x00F5)  # BM_CLICK
        window = wait_until(lambda: matching_window(child.pid, "WimdAppearance"), child)
        assert capture(window, out / "theme-cards.png")
        message(window, 0x0111, 431)
        combo, size = item(window, 402), item(window, 404)
        first, second = item(window, 423), item(window, 424)
        assert all(message(item(window, field), 0x0140) == 0 for field in range(402, 406))
        first_before = crop(window, first, out / "font-samples.png")
        second_before = crop(window, second, out / "font-samples-initial.png")
        assert message(size, 0x0146) == 41  # CB_GETCOUNT
        message(size, 0x014F, 1)
        assert message(size, 0x0157)
        message(size, 0x014F, 0)
        filter_font(window, 402, "wenkai mono", "霞鹜文楷等宽（内置）")
        assert message(combo, 0x0147) == 0
        message(window, 0x0111, (1 << 16) | 402, combo)
        message(size, 0x014E, 24 - 8)
        message(window, 0x0111, (1 << 16) | 404, size)
        assert text(size) == "24"
        first_after = crop(window, first, out / "font-samples-selected.png")
        second_after = crop(window, second, out / "font-samples-independent.png")
        assert ImageChops.difference(first_before, first_after).getbbox()
        assert not ImageChops.difference(second_before, second_after).getbbox()
        edit = USER32.FindWindowExW(size, None, "Edit", None)
        set_text(edit, "37")
        message(window, 0x0111, (5 << 16) | 404, size)
        assert text(size) == "37"
        first_typed = crop(window, first, out / "font-samples-typed.png")
        assert ImageChops.difference(first_after, first_typed).getbbox()
        assert not event(log, "appearance_applied", lambda row: row["details"]["operation"] is not None)
        message(window, 0x0111, 2)
        wait_until(lambda: not matching_window(child.pid, "WimdAppearance"), child)
    finally:
        close(child, host, out)


def code_controls(exe, out):
    out.mkdir()
    fixture = out / "宽代码.md"
    code = 'let example = "' + "ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789 " * 13 + '";\n'
    fixture.write_text(f"```rust\n{code}```\n", encoding="utf-8")
    child, host, editor, preview, log = spawn(exe, out, fixture)
    original_cursor = w.POINT()
    cursor_saved = USER32.GetCursorPos(ct.byref(original_cursor))
    try:
        command(host, 125)
        wait_until(lambda: not USER32.IsWindowVisible(editor) and event(log, "preview_first_draw"), child)
        scale = USER32.GetDpiForWindow(preview) / 96
        repaint(preview)
        before = preview_picture(host, preview, out / "code-initial.png")
        margin = round(preview_margin(before.width / scale) * scale)
        left, right = margin + round(12 * scale), before.width - margin - round(12 * scale)
        button_x, button_y = right - round(15 * scale), round(62 * scale)
        card = (right - round(31 * scale), round(48 * scale), right, round(75 * scale))
        initial_icon = before.crop(card)
        move_pointer(host, preview, button_x, button_y, child)
        message(preview, 0x0200, 0, point(button_x, button_y))
        sleep(0.19)
        repaint(preview)
        hovered = preview_picture(host, preview, out / "code-hover.png").crop(card)
        assert ImageChops.difference(initial_icon, hovered).getbbox()
        message(preview, 0x0201, 1, point(button_x, button_y))
        message(preview, 0x0202, 0, point(button_x, button_y))
        started = monotonic()
        copied = wait_until(lambda: event(log, "preview_code_copy"), child)["details"]
        assert copied["success"] and copied["bytes"] == len(code.encode())

        def green_icon(name):
            repaint(preview)
            icon = preview_picture(host, preview, out / f"{name}.png").crop(card)
            return any(g >= r + 40 and g >= b + 30 for r, g, b in icon.getdata())

        assert green_icon("code-copied")
        sleep(max(0, 2.65 - (monotonic() - started)))
        assert green_icon("code-copied-before-expiration")
        sleep(max(0, 3.15 - (monotonic() - started)))
        assert not green_icon("code-copied-expired")

        x, _, y = light_code_rail(before, scale)
        target = left + (right - left) * 3 // 4
        message(preview, 0x0201, 1, point(x, y))
        message(preview, 0x0200, 1, point(target, y))
        repaint(preview)
        dragging = preview_picture(host, preview, out / "code-dragging.png")
        assert ImageChops.difference(before.crop((left, round(63 * scale), right, y - 4)),
                                     dragging.crop((left, round(63 * scale), right, y - 4))).getbbox()
        message(preview, 0x0202, 0, point(target, y))
        scroll = wait_until(lambda: event(log, "preview_code_scroll"), child)
        assert scroll["details"]["offset"] > 0
        assert fixture.read_text(encoding="utf-8") == f"```rust\n{code}```\n"
    finally:
        if cursor_saved:
            USER32.SetCursorPos(original_cursor.x, original_cursor.y)
        close(child, host, out)


def typography(exe, out):
    out.mkdir()
    fixture = out / "公式与标题.md"
    fixture.write_text(
        "# Markdown 标题\n\n正文段落。\n\n## 公式\n\n"
        "$$\ng_{k,\\mathrm{opt}}\n=\n"
        "\\frac{\\mathbb{E}[d_ku_k^*]}{\\mathbb{E}[|u_k|^2]}\n$$\n\n行内公式 $u_k^2$。\n",
        encoding="utf-8",
    )
    child, host, _, preview, log = spawn(exe, out, fixture)
    try:
        command(host, 125)
        wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] >= 2), child)
        repaint(preview)
        screenshot = preview_picture(host, preview, out / "headings-and-formulas.png")
        px = USER32.GetDpiForWindow(preview) / 96
        midpoint = screenshot.width // 2
        background = screenshot.getpixel((2, 2))
        dividers = [y for y in range(round(45 * px), round(215 * px))
                    if screenshot.getpixel((midpoint, y)) != background
                    and all(screenshot.getpixel((x, y)) == screenshot.getpixel((midpoint, y))
                            for x in range(midpoint - round(90 * px), midpoint + round(90 * px)))]
        assert dividers and dividers[-1] - dividers[0] >= round(75 * px)
        return {"heading_dividers": dividers}
    finally:
        close(child, host, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    exe, out = args.exe.resolve(), args.output.resolve()
    out.mkdir(parents=True)
    appearance(exe, out / "appearance")
    code_controls(exe, out / "code")
    result = typography(exe, out / "typography")
    (out / "evidence.json").write_text(json.dumps(result, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
