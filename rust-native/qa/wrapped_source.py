"""Check wrapped source ink in a private desktop and jump overlays on the secondary display."""
import sys
import time
from pathlib import Path

from PIL import Image, ImageChops
from capture_hwnd import capture
from jump_feedback import click
import jump_navigation as isolated
from motion import area_of, check_display, place, secondary_display, shot
from round21_flicker import visible_box
from source_style import message, session, u, wait_until


LINE = "所以 GSC 的核心矛盾是：**抑制得不够，干扰还在；抑制得太狠，目标也会受伤。**"
SAMPLE = "# 语音定位测试\r\n\r\n" + LINE + "\r\n\r\n下一个段落不动。\r\n"
JUMPS = "\r\n\r\n".join(["# 方位记录", "- 位于目标角度方向上的人在说话，这是**目标声源**；\r\n- 下一项记录其他方向。",
                          "这是一段连续的中文文字，用来检查自动折行。" * 5 + "终点。", "后面的段落不应高亮。"])


def point(ed, pos):
    return message(ed, 2164, 0, pos), message(ed, 2165, 0, pos)


def drag(exe, out, work, family, theme):
    with isolated.session(exe, out, SAMPLE, work, theme, family=family) as (child, host, ed, _, _):
        start = SAMPLE.encode().index(LINE.encode())
        offsets = [start + len(LINE[:i].encode()) for i in range(len(LINE) + 1)]
        for width, rows in [(1086, 3), (1640, 1)]:
            # Pressing inside a previous selection starts a drag-and-drop.
            message(ed, 2160, 0, 0)
            place(host, work, width, 732)
            wait_until(lambda: message(ed, 2235, 2) == rows, child, 3)
            time.sleep(.15)
            height = message(ed, 2279)
            positions = [point(ed, pos) for pos in offsets]
            x0, top = positions[8]
            assert (top > positions[0][1]) == (rows > 1)
            samples = [8, 9, 10, 15, 21, 20, 23, 17, 7, 10, 20]
            for frame, index in enumerate(samples):
                x, y = positions[index]
                assert y == top
                pt = (x + 1) | ((y + height // 2) << 16)
                # Only deliver mouse messages to our isolated control. Never move the system pointer.
                message(ed, 0x201 if frame == 0 else 0x200, 1, pt)
                wait_until(lambda: message(ed, 2008) == offsets[index], child, 2)
                if frame == len(samples) - 1:
                    message(ed, 0x202, 0, pt)
                assert message(ed, 2009) == offsets[8] and message(ed, 2008) == offsets[index]
                assert positions == [point(ed, pos) for pos in offsets]
                assert message(ed, 2235, 2) == rows
                check_display(host, work)
                path = out / f"{width}-{frame}.png"
                assert capture(ed, path)
                with Image.open(path) as current:
                    if frame == 0:
                        before = current.copy()
                        continue
                    # The selection and its two-pixel caret may change. Even one
                    # displaced glyph outside those bounds must fail the test.
                    diff = ImageChops.difference(before, current)
                    changed = diff.getbbox()
                    left, right = sorted((x, x0))
                    assert changed and changed[2] - changed[0] >= right - left - 2
                    assert left - 2 <= changed[0] and changed[2] <= right + 3, (path, changed, left, right)
                    assert top == changed[1] and changed[3] == top + height, (path, changed)
            assert not message(ed, 2159)
            print("PASS drag", theme, family, width, rows, "rows, 10 comparisons", flush=True)


def jumps(exe, out, work, theme):
    with session(exe, out, JUMPS, work, theme) as (child, host, ed, pv, _):
        assert u.GetDpiForWindow(host) == 96
        time.sleep(.3)
        place(host, work, 1086, 732, True)
        wait_until(lambda: visible_box(host, area_of(host)), child, 3)
        time.sleep(.2)
        for x, y, line, count in [(195, 123, 2, 2), (145, 236, 5, 5)]:
            check_display(host, work)
            click(host, ed, pv, x, y)
            time.sleep(.25)
            pos = message(ed, 2008)
            assert message(ed, 2166, pos) == line and pos == message(ed, 2009)
            first, top = point(ed, pos)
            last, bottom = point(ed, message(ed, 2136, line))
            left, _ = point(ed, message(ed, 2167, line))
            h = message(ed, 2279)
            assert bottom - top == (count - 1) * h and left < last < first
            name = f"jump{line}"
            assert shot(host, name, out)
            hx, hy, _, _ = area_of(host)
            ex, ey, width, _ = area_of(ed)
            with Image.open(out / (name + ".png")) as img:
                def pixel(dx, dy):
                    return img.getpixel((ex - hx + dx, ey - hy + dy + 1))

                paper = pixel(left + 5, bottom + h)
                tint = pixel(last - 4, bottom)
                assert tint != paper and pixel(left + 5, bottom) == tint
                assert pixel(last + 4, bottom) == pixel(left - 4, bottom) == paper
                assert pixel(first - 4, top) != pixel(first + 4, top) == pixel(width - 15, top)
                for row in range(top + h, bottom, h):
                    assert pixel(left + 5, row) == pixel(width - 15, row) == tint
                print("PASS jump", theme, count, "display rows", (first, top), (last, bottom), flush=True)


if __name__ == "__main__":
    exe, out = map(lambda s: Path(s).resolve(), sys.argv[1:3])
    if "--drag" in sys.argv:
        # Share the unshown desktop fixture used by jump_navigation.py.
        desk = u.CreateDesktopW(isolated.name, None, None, 0, 0x00ff, None)
        assert desk and u.SetThreadDesktop(desk)
        work = secondary_display()
        assert work[2] - work[0] >= 1640
        for family in ["lxgw-wenkai-mono", "lxgw-wenkai", "lxgw-marker-gothic"]:
            for theme in ["rose", "dark"]:
                drag(exe, out / family / theme, work, "wimd:" + family, theme)
    else:
        work = secondary_display()
        for theme in ["rose", "dark"]:
            jumps(exe, out / theme, work, theme)
