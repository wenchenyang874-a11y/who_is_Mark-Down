"""Verify transparent formula pixels, whole-row input and all themed rails."""

import argparse
import ctypes as ct
import json
from ctypes import wintypes as w
from pathlib import Path
from time import sleep

from PIL import Image

from round2 import command, event, message, spawn
from round4_render import preview_picture, repaint
from round8_appearance import apply, begin, select_theme
from round10_workspace import close
from round12_navigation import shot, top_child
from round13_scroll import bounds, point
from smoke import USER32, wait_until


def crop(host, control, path):
    shot(host, path)
    window, child = bounds(host), bounds(control)
    with Image.open(path) as image:
        return image.crop((child.left - window.left, child.top - window.top,
                           child.right - window.left, child.bottom - window.top))


def grip(image, active=False):
    x = image.width // 2
    surface = image.getpixel((0, 0))
    rows = [y for y in range(1, image.height - 1)
            if (image.getpixel((x, y)) == (149, 204, 211) if active
                else image.getpixel((x, y)) != surface)]
    assert rows
    return rows[0], rows[-1]


def reject_stale_hover(host, rail, out, name):
    before = crop(host, rail, out / f"{name}-idle.png")
    cursor = w.POINT()
    assert USER32.GetCursorPos(ct.byref(cursor))
    area = bounds(rail)
    assert not (area.left <= cursor.x < area.right and area.top <= cursor.y < area.bottom), name
    message(rail, 0x0200, 0, point(before.width // 2, 18))
    sleep(0.06)
    after = crop(host, rail, out / f"{name}-after-stale-move.png")
    assert before.tobytes() == after.tobytes(), name


def exercise(exe, out):
    fixture = out / "混合预览.md"
    source = "$$\\frac{d_k}{u_k}$$\n\n" + "".join(
        f"## {'长标题用来检查圆角范围与省略号' * 12 if index == 1 else f'章节 {index:02}'}\n\n"
        f"{'这是一段用于改变预览可见块数量的测试正文。' * (36 if index % 5 == 0 else 1)}\n\n"
        for index in range(90)
    )
    fixture.write_bytes(source.encode())
    child, host, editor, preview, log = spawn(exe, out, fixture)
    try:
        wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] >= 1), child)
        settings = begin(child, host)
        select_theme(settings, 8)
        assert apply(child, settings, log, close=True)["palette"] == "midnight"
        shot(host, out / "formula-transparent.png")
        repaint(preview)
        image = preview_picture(host, preview, out / "formula-transparent.png")
        scale = USER32.GetDpiForWindow(preview) / 96
        mid = image.width // 2
        # Cover the whole fraction below the page inset. Sampling only the
        # top of the italic numerator gives a biased horizontal midpoint.
        patch = image.crop((mid - round(40 * scale), round(50 * scale),
                            mid + round(40 * scale), round(125 * scale)))
        colors = {color: count for count, color in patch.getcolors(patch.width * patch.height)}
        background = image.getpixel((1, 1))
        assert colors.get(background, 0) / (patch.width * patch.height) > 0.8
        assert any(min(color) > 150 for color in colors) and (255, 255, 255) not in colors
        ink_columns = [x for x in range(patch.width)
                       if any(min(patch.getpixel((x, y))) > 150 for y in range(patch.height))]
        assert abs((min(ink_columns) + max(ink_columns)) / 2 - patch.width / 2) < 4 * scale

        command(host, 152)
        tree = USER32.GetDlgItem(host, 156)
        rail = USER32.GetDlgItem(host, 187)
        wait_until(lambda: USER32.IsWindowVisible(tree) and USER32.IsWindowVisible(rail), child)
        assert top_child(host, rail) == rail
        editor_rail, preview_rail = (USER32.GetDlgItem(host, id) for id in (185, 186))
        for y in (12, 55, 100, 150, 222):
            message(tree, 0x0200, 0, point(70, y))
        message(tree, 0x02A3)
        for handle, name in [(editor_rail, "editor-rail"), (preview_rail, "preview-rail"), (rail, "sidebar-rail")]:
            reject_stale_hover(host, handle, out, name)

        row_height = message(tree, 0x111c)
        base = crop(host, tree, out / "outline-idle.png")
        message(tree, 0x0200, 0, point(160, row_height // 2))
        sleep(0.14)
        hovered = crop(host, tree, out / "outline-hover.png")
        assert hovered.getpixel((160, row_height // 2)) != base.getpixel((160, row_height // 2))
        message(tree, 0x0200, 0, point(160, row_height + row_height // 2))
        sleep(0.14)
        long = crop(host, tree, out / "outline-hover-long-title.png")
        assert long.crop((110, 0, long.width - 20, row_height)).tobytes() == base.crop((110, 0, base.width - 20, row_height)).tobytes()
        message(tree, 0x02A3, 0, 0)
        returned = crop(host, tree, out / "outline-hover-cleared.png")
        restored_rows = (0, 0, returned.width - 20, row_height * 2)
        assert returned.crop(restored_rows).tobytes() == base.crop(restored_rows).tobytes()

        # Click well to the right of the short title, inside the highlighted row.
        message(tree, 0x0201, 1, point(160, row_height // 2))
        message(tree, 0x0202, 0, point(160, row_height // 2))
        wait_until(lambda: message(tree, 0x110A, 9), child)
        wait_until(lambda: event(log, "outline_navigate"), child)
        shot(host, out / "whole-row-selected.png")

        before = message(tree, 0x110A, 5)
        message(rail, 0x0100, 0x23)  # End
        wait_until(lambda: message(tree, 0x110A, 5) != before, child)
        message(rail, 0x0100, 0x24)  # Home
        wait_until(lambda: message(tree, 0x110A, 5) == before, child)
        side_thumb = crop(host, rail, out / "sidebar-drag-start.png")
        side_top, side_bottom = grip(side_thumb)
        side_grab = (side_top + side_bottom) // 2
        side_x = side_thumb.width // 2
        message(rail, 0x0201, 1, point(side_x, side_grab))
        message(rail, 0x0200, 1, point(side_x, side_grab + 160))
        message(rail, 0x0202, 0, point(side_x, side_grab + 160))
        wait_until(lambda: message(tree, 0x110A, 5) != before, child)

        message(preview_rail, 0x0100, 0x24)
        repaint(preview)
        idle = crop(host, preview_rail, out / "drag-start.png")
        top, bottom = grip(idle)
        grab = (top + bottom) // 2
        x = idle.width // 2
        message(preview_rail, 0x0201, 1, point(x, grab))
        for delta in (64, 150, 245):
            message(preview_rail, 0x0200, 1, point(x, grab + delta))
            current = crop(host, preview_rail, out / f"drag-{delta}.png")
            actual_top, actual_bottom = grip(current, active=True)
            assert abs(actual_top - top - delta) <= 2, (actual_top, top, delta)
            assert abs((actual_bottom - actual_top) - (bottom - top)) <= 2
        last = event(log, "preview_scroll_mapped")["details"]["row"]
        message(preview_rail, 0x0202, 0, point(x, grab + 330))
        wait_until(lambda: message(editor, 2152) > 100, child)
        wait_until(lambda: event(log, "preview_scroll_mapped")["details"]["row"] > last, child)
        message(editor_rail, 0x0100, 0x24)
        editor_idle = crop(host, editor_rail, out / "editor-drag-start.png")
        editor_top, editor_bottom = grip(editor_idle)
        editor_grab = (editor_top + editor_bottom) // 2
        editor_x = editor_idle.width // 2
        message(editor_rail, 0x0201, 1, point(editor_x, editor_grab))
        message(editor_rail, 0x0200, 1, point(editor_x, editor_grab + 190))
        message(editor_rail, 0x0202, 0, point(editor_x, editor_grab + 190))
        wait_until(lambda: message(editor, 2152) > 100, child)
        assert fixture.read_bytes() == source.encode() and not message(editor, 2159)
    finally:
        close(child, host, out)
    return {"transparent_formula_in_dark_theme": True, "all_three_rails_reject_stale_hover": True,
            "no_sidebar_hover_trails": True, "outline_click_in_blank_space": True,
            "sidebar_scroll_uses_native_range": True, "thumb_tracks_pointer_and_final_release": True}


def verify_preview_grip(exe, out):
    """The wheel changes the grip position, independent of visible block counts."""
    out.mkdir(parents=True, exist_ok=False)
    fixture = out / "mixed-height.md"
    fixture.write_text("".join(
        f"## Section {index:02d}\n\n"
        f"{'高低不均匀的预览滚动条样本。' * 40 if index % 4 == 0 else 'Short preview line.'}\n\n"
        for index in range(1, 38)
    ), encoding="utf-8")
    child, host, _, preview, log = spawn(exe, out, fixture)
    try:
        wait_until(lambda: event(log, "preview_first_draw", lambda row: row["details"]["revision"] == 1), child)
        rail = USER32.GetDlgItem(host, 186)
        samples = [grip(crop(host, rail, out / "grip-00.png"))]
        for index, delta in enumerate([-120] * 12 + [120] * 6, start=1):
            message(preview, 0x020A, (delta & 0xffff) << 16)
            repaint(preview)
            repaint(rail)
            samples.append(grip(crop(host, rail, out / f"grip-{index:02d}.png")))
        lengths = [bottom - top + 1 for top, bottom in samples]
        positions = [top for top, _ in samples]
        assert max(positions) > positions[0] and positions[-1] < max(positions), positions
        assert max(lengths) - min(lengths) <= 2, lengths
    finally:
        close(child, host, out)
    return True


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    exe = args.exe.resolve()
    evidence = exercise(exe, out)
    evidence["preview_grip_stays_stable_on_wheel"] = verify_preview_grip(exe, out / "mixed-height")
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
