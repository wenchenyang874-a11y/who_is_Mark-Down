"""Exercise high-rate split dragging and matrix row lengths in the portable app."""

import argparse
from collections import Counter
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
from time import sleep

from PIL import ImageGrab

from round2 import command, event, message, spawn
from round4_render import preview_picture, repaint
from round8_appearance import apply, begin, item, select_theme
from round10_workspace import close
from round13_scroll import bounds, point
from smoke import USER32, wait_until


USER32.ClientToScreen.argtypes = (w.HWND, ct.POINTER(w.POINT))
USER32.GetAncestor.argtypes = (w.HWND, w.UINT)
USER32.GetAncestor.restype = w.HWND
USER32.GetCursorPos.argtypes = (ct.POINTER(w.POINT),)
USER32.SetCursorPos.argtypes = (ct.c_int, ct.c_int)
USER32.SetWindowPos.argtypes = (w.HWND, w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.UINT)
USER32.WindowFromPoint.argtypes = (w.POINT,)
USER32.WindowFromPoint.restype = w.HWND
DWM = ct.WinDLL("dwmapi")


def visible_client(host, file):
    assert DWM.DwmFlush() == 0
    area = w.RECT()
    origin = w.POINT()
    assert USER32.GetClientRect(host, ct.byref(area))
    assert USER32.ClientToScreen(host, ct.byref(origin))
    assert all(
        USER32.GetAncestor(USER32.WindowFromPoint(w.POINT(origin.x + x, origin.y + y)), 2) == host
        for x, y in [(20, 20), (area.right - 20, 20), (area.right // 2, area.bottom - 20)]
    ), "The probe's client area is covered"
    image = ImageGrab.grab(bbox=(origin.x, origin.y, origin.x + area.right, origin.y + area.bottom))
    image.save(file)
    return image, origin


def chrome_rect(host, id, origin):
    bound = bounds(item(host, id))
    return (bound.left - origin.x, bound.top - origin.y,
            bound.right - origin.x, bound.bottom - origin.y)


def button_ink(image, rect):
    x0, y0, x1, y1 = rect
    inside = image.crop((x0 + 7, y0 + 5, x1 - 7, y1 - 5))
    pixels = Counter(inside.getdata())
    background, _ = pixels.most_common(1)[0]
    return sum(count for color, count in pixels.items()
               if max(abs(a - b) for a, b in zip(color, background)) >= 50)


def long_lines(image, origin, splitter):
    accent = (155, 82, 111)
    top = splitter.top - origin.y + 45
    bottom = splitter.bottom - origin.y - 45
    for x in range(image.width // 5, image.width - 40):
        if all(image.getpixel((x, y)) == accent for y in range(top, bottom, 13)):
            yield x + origin.x


def split_drag(exe, out):
    out.mkdir()
    fixture = out / "分栏拖动.md"
    code = ("let wide = 1234567890; " * 25).strip()
    fixture.write_text(("# 章节\n\n正文段落。\n\n```rust\n" + code + "\n```\n\n") * 26,
                       encoding="utf-8")
    child, host, _, preview, log = spawn(exe, out, fixture)
    cursor = w.POINT()
    saved = USER32.GetCursorPos(ct.byref(cursor))
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        settings = begin(child, host)
        select_theme(settings, 4)
        assert apply(child, settings, log, close=True)["palette"] == "rose"
        command(host, 121)  # split
        message(host, 0x0112, 0xF030)  # SC_MAXIMIZE
        splitter = USER32.FindWindowExW(host, None, "WimdNativeSplitter", "分隔条")
        wait_until(lambda: USER32.IsWindowVisible(splitter), child)
        assert USER32.SetWindowPos(host, -1, 0, 0, 0, 0, 0x13)
        USER32.SetForegroundWindow(host)
        pane = bounds(preview)
        assert USER32.SetCursorPos(pane.left + 30, pane.top + 190)
        sleep(0.16)
        before, origin = visible_client(host, out / "split-before.png")
        buttons = [190, 102, 103, 170, 124, 121, 125, 129, 150, 151, 152]
        chrome = {id: button_ink(before, chrome_rect(host, id, origin)) for id in buttons}
        assert min(chrome.values()) >= 10, chrome
        initial = bounds(splitter)
        grab = (initial.right - initial.left) // 2
        y = (initial.bottom - initial.top) // 2
        move_count = 105
        message(splitter, 0x0201, 1, point(grab, y))
        for group in range(3):
            for turn in range(move_count // 3):
                target = initial.left + grab + round(((turn + group * 2) % 9 - 4) * before.width * 0.055)
                assert USER32.PostMessageW(splitter, 0x0200, 1, point(target - bounds(splitter).left, y))
            sleep(0.055)
            message(splitter, 0)
            frame, origin = visible_client(host, out / f"split-drag-{group}.png")
            rail = bounds(splitter)
            lines = list(long_lines(frame, origin, rail))
            assert lines and all(rail.left <= line < rail.right for line in lines), (lines, rail.left, rail.right)
            for id, ink in chrome.items():
                assert button_ink(frame, chrome_rect(host, id, origin)) >= ink * 0.8, id
        target = initial.left + grab + round(before.width * 0.15)
        message(splitter, 0x0200, 1, point(target - bounds(splitter).left, y))
        message(splitter, 0x0202, 0, point(target - bounds(splitter).left, y))
        record = wait_until(lambda: event(log, "splitter_drag"), child)["details"]
        assert record["released"] and record["mouse_moves"] >= move_count
        assert 2 <= record["layouts"] < record["mouse_moves"] // 2, record
        rail = bounds(splitter)
        assert abs(rail.left + grab - target) <= 3, (rail.left, grab, target)
        sleep(0.04)
        after, origin = visible_client(host, out / "split-released.png")
        assert not list(long_lines(after, origin, rail))
        for id, ink in chrome.items():
            assert button_ink(after, chrome_rect(host, id, origin)) >= ink * 0.8, id
        return record
    finally:
        if saved:
            USER32.SetCursorPos(cursor.x, cursor.y)
        close(child, host, out)


FORMULA = r"""\mathbf{h}_k=
\begin{bmatrix}
\dfrac{1}{A_k}\\[6pt]
\dfrac{a_k^*}{A_k}
\end{bmatrix},
\qquad
\mathbf{b}_k=
\begin{bmatrix}
-\dfrac{a_k}{\sqrt{A_k}}\\[6pt]
\dfrac{1}{\sqrt{A_k}}
\end{bmatrix}"""


def matrix_spacing(exe, out):
    out.mkdir()
    fixture = out / "矩阵行距.md"
    fixture.write_text(f"$$\n{FORMULA}\n$$\n\n$$\n{FORMULA.replace('[6pt]', '')}\n$$\n", encoding="utf-8")
    original = fixture.read_bytes()
    child, host, editor, preview, log = spawn(exe, out, fixture)
    try:
        command(host, 125)
        wait_until(lambda: not USER32.IsWindowVisible(editor)
                   and event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] == 2), child)
        repaint(preview)
        image = preview_picture(host, preview, out / "matrix-spacing.png")
        mid = image.width // 2
        ink_rows = []
        for y in range(image.height):
            ink = [x for x in range(max(0, mid - 300), min(image.width, mid + 300))
                   if max(image.getpixel((x, y))) < 170]
            if ink:
                ink_rows.append((y, ink[0], ink[-1]))
        assert ink_rows
        bands = [[]]
        for y, left, right in ink_rows:
            if bands[-1] and y - bands[-1][-1][0] > 22:
                bands.append([])
            bands[-1].append((y, left, right))
        assert len(bands) == 2
        widths = [max(row[2] for row in band) - min(row[1] for row in band) + 1 for band in bands]
        heights = [band[-1][0] - band[0][0] + 1 for band in bands]
        assert abs(widths[0] - widths[1]) <= 2, widths
        assert heights[0] >= heights[1] + 5, heights
        assert fixture.read_bytes() == original
        return {"widths_px": widths, "heights_px": heights}
    finally:
        close(child, host, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    exe, output = args.exe.resolve(), args.output.resolve()
    output.mkdir(parents=True)
    evidence = {"matrix": matrix_spacing(exe, output / "matrix"),
                "splitter": split_drag(exe, output / "splitter")}
    print(json.dumps(evidence))
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
