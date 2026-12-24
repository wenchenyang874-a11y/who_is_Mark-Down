"""Exercise the image viewer, including real Win32 rendering and Save As."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
from hashlib import sha256
import json
from pathlib import Path
from time import sleep

from PIL import Image, ImageChops

from round2 import command, event, message, spawn, terminal
from round2_dialogs import file_dialog
from round4_render import preview_picture, repaint
from smoke import USER32, matching_window, records, wait_until

VIEWER = "WimdPictureViewer"
LINK_COLOR = (19, 139, 80)
SMALL_COLOR = (227, 92, 30)
BLUE = (38, 95, 224)
STRIPE_A = (32, 49, 87)
STRIPE_B = (242, 222, 132)

USER32.ClientToScreen.argtypes = (w.HWND, ct.POINTER(w.POINT))
USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND
USER32.GetWindow.argtypes = (w.HWND, w.UINT)
USER32.GetWindow.restype = w.HWND
USER32.IsWindowEnabled.argtypes = (w.HWND,)


def pack(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def screen_point(window, coordinates):
    point = w.POINT(*coordinates)
    assert USER32.ClientToScreen(window, ct.byref(point))
    return pack(point.x, point.y)


def find_color(image, color):
    difference = ImageChops.difference(image, Image.new("RGB", image.size, color))
    for y in range(difference.height):
        row = difference.crop((0, y, difference.width, y + 1)).tobytes()
        position = row.find(bytes(12))
        if position != -1:
            return (position // 3 + 2, y)
    raise AssertionError(f"Preview picture with color {color} did not render")


def finish(child, host, editor, output):
    if dialog := matching_window(child.pid, "#32770"):
        command(dialog, 2)
        wait_until(lambda: not matching_window(child.pid, "#32770"), child)
    if child.poll() is None:
        while message(editor, 2159) and message(editor, 2174):
            message(editor, 2176)
        USER32.PostMessageW(host, 0x0010, 0, 0)
    assert terminal(child, output) == 0


def fixture(output):
    Image.new("RGB", (106, 44), LINK_COLOR).save(output / "linked.png")
    Image.new("RGB", (186, 48), SMALL_COLOR).save(output / "small.png")
    width, height = 2400, 1500
    blue = bytes((*BLUE, 255)) * width
    stripes = (bytes((*STRIPE_A, 255)) + bytes((*STRIPE_B, 255))) * (width // 2)
    big = Image.frombytes("RGBA", (width, height), blue * 160 + stripes * (height - 160))
    big.putpixel((width - 1, height - 1), (0, 0, 0, 0))
    big.save(output / "original.png")
    target = output / "anchor.md"
    target.write_text("# 前言\n\n# 图像链接目标\n", encoding="utf-8")
    source = output / "图片查看器.md"
    source.write_text("# 原生图片查看器\n\n[![链接图](linked.png)](anchor.md#图像链接目标)\n\n"
                      "![第二张图](small.png)\n\n![大图](original.png)\n", encoding="utf-8")
    return source


def exercise(exe, output):
    source = fixture(output)
    original = output / "original.png"
    digest = sha256(original.read_bytes()).digest()
    child, host, editor, preview, log = spawn(exe, output, source)
    evidence = {}
    try:
        wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] == 3), child)
        viewport = preview_picture(host, preview, output / "preview.png")
        linked, small, big = [find_color(viewport, rgb) for rgb in [LINK_COLOR, SMALL_COLOR, BLUE]]

        # A right click offers an independent image action for a linked picture.
        assert USER32.PostMessageW(preview, 0x007B, preview, screen_point(preview, linked))
        wait_until(lambda: matching_window(child.pid, "#32768"), child, 5)
        assert USER32.PostMessageW(host, 0x0100, 0x28, 1)
        assert USER32.PostMessageW(host, 0x0100, 0x0D, 1)
        window = wait_until(lambda: matching_window(child.pid, VIEWER), child)
        assert USER32.GetWindow(window, 4) == host
        canvas = wait_until(lambda: USER32.GetDlgItem(window, 308), child)
        status = wait_until(lambda: USER32.GetDlgItem(window, 307), child)
        def status_text():
            buffer = ct.create_unicode_buffer(256)
            message(status, 0x000D, len(buffer), ct.addressof(buffer))
            return buffer.value

        def save_button(id):
            button = USER32.GetDlgItem(window, id)
            assert button
            wait_until(lambda: USER32.IsWindowEnabled(button), child)
            command(window, id)

        def displayed(width, height):
            return wait_until(lambda: event(log, "picture_displayed",
                              lambda row: (row["details"]["width"], row["details"]["height"]) == (width, height)), child)

        displayed(106, 44)
        assert USER32.IsWindowEnabled(host)
        assert not event(log, "preview_document_link")
        evidence["linked_picture_context_action_and_modeless_owner"] = True

        # Queue several document preview activations before returning to the viewer.
        for position in (big, small, big):
            assert USER32.PostMessageW(preview, 0x0202, 0, pack(*position))
        row = displayed(2400, 1500)
        wait_until(lambda: "2400 × 1500" in status_text(), child)
        requested = event(log, "picture_view_requested")["details"]["operation"]
        if row["details"]["operation"] != requested:
            wait_until(lambda: event(log, "picture_displayed", lambda row: row["details"]["operation"] == requested), child)
        assert matching_window(child.pid, VIEWER) == window
        assert event(log, "picture_load_stage", lambda row: row["details"]["operation"] == requested)["details"]["cache_hit"]
        evidence["latest_picture_wins_on_same_window_and_reuses_original"] = True
        repaint(canvas)
        preview_picture(window, canvas, output / "image-fit.png")

        fit_label = status_text()
        message(canvas, 0x203, 1, pack(100, 100))
        wait_until(lambda: "100%" in status_text(), child)
        message(canvas, 0x203, 1, pack(100, 100))
        wait_until(lambda: status_text() == fit_label, child)

        # At 100%, adjacent outputs alternate exactly as the source pixels do.
        assert USER32.PostMessageW(canvas, 0x0100, ord("1"), 0)
        wait_until(lambda: "100%" in status_text(), child)
        repaint(canvas)
        actual = preview_picture(window, canvas, output / "image-actual.png")
        line = [actual.getpixel((x, actual.height // 2)) for x in range(30, 94)]
        assert set(line) == {STRIPE_A, STRIPE_B} and all(a != b for a, b in zip(line, line[1:])), line
        evidence["actual_pixels"] = {"dimensions": [2400, 1500], "dpi": row["details"]["dpi"], "alternating_physical_pixels": len(line)}

        # Move by one physical pixel: the stripe phase reverses.
        message(canvas, 0x0201, 1, pack(50, 50))
        message(canvas, 0x0200, 1, pack(51, 50))
        message(canvas, 0x0202, 0, pack(51, 50))
        repaint(canvas)
        moved = preview_picture(window, canvas, output / "image-panned.png")
        assert moved.getpixel((40, actual.height // 2)) != actual.getpixel((40, actual.height // 2))
        message(canvas, 0x020A, 120 << 16, screen_point(canvas, (60, 60)))
        wait_until(lambda: "125%" in status_text(), child)
        evidence["drag_and_wheel_zoom"] = True
        repaint(canvas)
        zoomed = preview_picture(window, canvas, output / "image-navigator.png")
        scale = USER32.GetDpiForWindow(canvas) / 96
        accent = {(83, 86, 189), (174, 184, 255)}

        def navigator_box(image):
            points = [(x, y)
                      for x in range(image.width - round(175 * scale), image.width - round(10 * scale))
                      for y in range(image.height - round(120 * scale), image.height - round(10 * scale))
                      if image.getpixel((x, y)) in accent]
            assert len(points) > 20, "navigator viewport outline is missing"
            return min(x for x, _ in points), min(y for _, y in points), max(x for x, _ in points), max(y for _, y in points)

        assert navigator_box(actual) != navigator_box(zoomed)
        message(canvas, 0x0201, 1, pack(50, 50))
        message(canvas, 0x0200, 1, pack(190, 98))
        message(canvas, 0x0202, 0, pack(190, 98))
        repaint(canvas)
        navigator_panned = preview_picture(window, canvas, output / "image-navigator-panned.png")
        assert navigator_box(zoomed) != navigator_box(navigator_panned)
        evidence["navigator_tracks_pan_and_zoom"] = True
        jump_x = navigator_panned.width - round(151 * scale)
        jump_y = navigator_panned.height - round(94 * scale)
        message(canvas, 0x0201, 1, pack(jump_x, jump_y))
        message(canvas, 0x0202, 0, pack(jump_x, jump_y))
        repaint(canvas)
        jumped = preview_picture(window, canvas, output / "image-navigator-click.png")
        assert navigator_box(jumped) != navigator_box(navigator_panned)
        assert "125%" in status_text()
        evidence["navigator_click_jumps_without_changing_zoom"] = True
        left, top, right, bottom = navigator_box(jumped)
        center_x, center_y = (left + right) // 2, (top + bottom) // 2
        message(canvas, 0x0201, 1, pack(center_x, center_y))
        message(canvas, 0x0200, 1, pack(center_x + round(58 * scale), center_y + round(27 * scale)))
        repaint(canvas)
        message(canvas, 0x0200, 0, pack(center_x + round(125 * scale), center_y))
        repaint(canvas)
        dragged = preview_picture(window, canvas, output / "image-navigator-dragged.png")
        assert navigator_box(dragged)[0] > left + round(36 * scale)
        message(canvas, 0x0202, 0, pack(center_x + round(75 * scale), center_y + round(28 * scale)))
        repaint(canvas)
        released = preview_picture(window, canvas, output / "image-navigator-released.png")
        assert navigator_box(released)[0] > navigator_box(dragged)[0]
        assert "125%" in status_text()
        evidence["navigator_drag_moves_selection_before_release"] = True

        for id, target in [(305, output / "副本.png"), (306, output / "透明 PNG.png")]:
            previous = event(log, "picture_save_finished")
            save_button(id)
            file_dialog(child, target)
            save = wait_until(lambda: event(log, "picture_save_finished", lambda entry: entry != previous), child)
            assert save["details"]["ok"], save
        assert sha256((output / "副本.png").read_bytes()).digest() == digest
        with Image.open(output / "透明 PNG.png") as png:
            assert png.size == (2400, 1500) and png.mode == "RGBA"
            assert png.getpixel((2399, 1499)) == (0, 0, 0, 0)
            assert png.getpixel((7, 100)) == (*BLUE, 255)
        evidence["original_bytes_and_full_size_alpha_png"] = True

        count = sum(row["stage"] == "picture_save_finished" for row in records(log))
        save_button(305)
        picker = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        command(picker, 2)
        wait_until(lambda: not matching_window(child.pid, "#32770"), child)
        assert sum(row["stage"] == "picture_save_finished" for row in records(log)) == count
        save_button(305)
        invalid = output / "invalid.jpg"
        file_dialog(child, invalid)
        failure = wait_until(lambda: event(log, "picture_save_finished", lambda row: not row["details"]["ok"]), child)
        assert failure["details"]["failure"][0] == "picture_target"
        assert not invalid.exists() and sha256(original.read_bytes()).digest() == digest
        assert not list(output.glob(".wimd-native-*.tmp"))
        evidence["cancel_and_invalid_target_protected"] = True

        size = message(editor, 2006)
        message(editor, 2025, size)
        message(editor, 0x0102, ord("中"), 1)
        assert message(editor, 2006) == size + len("中".encode())
        message(editor, 2176)
        assert message(editor, 2006) == size
        repaint(preview)
        assert USER32.PostMessageW(canvas, 0x0100, 0x1B, 0)
        wait_until(lambda: not matching_window(child.pid, VIEWER), child)
        # After the edit-and-undo round trip, wait for the fresh layout.
        wait_until(lambda: event(log, "preview_first_draw", lambda row: row["details"]["revision"] >= 3), child)
        message(preview, 0x0100, 0x09)
        message(preview, 0x0100, 0x09)
        message(preview, 0x0100, 0x09)
        message(preview, 0x0100, 0x0D)
        reopened = wait_until(lambda: matching_window(child.pid, VIEWER), child)
        assert reopened and USER32.IsWindowEnabled(host)
        evidence["editor_keeps_working_and_keyboard_can_reopen"] = True

        message(preview, 0x0202, 0, pack(*linked))
        navigation = wait_until(lambda: event(log, "preview_document_link"), child)
        assert navigation["details"]["line"] == 2
        assert not event(log, "picture_display_failed")
        evidence["left_click_linked_picture_follows_link"] = True
        assert "original.png" not in log.read_text(encoding="utf-8")
        evidence["diagnostics_exclude_resource_paths"] = True
        return evidence
    finally:
        # Escape any context menu left open after a failed assertion.
        if matching_window(child.pid, "#32768"):
            USER32.PostMessageW(host, 0x001F, 0, 0)
            sleep(0.05)
        finish(child, host, editor, output)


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
