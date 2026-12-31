"""Sample only the secondary screen area owned by a nonactivating test process."""
import ctypes as ct
import json
import sys
import time
from pathlib import Path

from PIL import Image
from motion import area_of, check_display, place, secondary_display
from round21_flicker import grab, visible_box
from source_style import event, message, session, shot, u, wait_until


FORMULA = "$$\r\nE\r\n=\r\n\\sum_{n=1}^{N} x_n^2\r\n+ y_n^2\r\n$$"
SECOND = "$$\r\nx + y = z\r\n$$"
LONG = "这里是一段需要在较窄编辑区内自动换行的中文。"
SAMPLE = "\r\n\r\n".join(["# 声学笔记", "## 能量公式", FORMULA,
                          "上式计算了两个通道的总能量。", SECOND,
                          "阈值 $a+b$ 与 $a+b$ 相同。", LONG * 6])


def click(host, ed, pv, x, y):
    """Set the modifier for this test's two queues only. No global input."""
    assert u.GetWindowLongW(host, -20) & 0x08000000  # WS_EX_NOACTIVATE
    tid = ct.WinDLL("kernel32").GetCurrentThreadId()
    target = u.GetWindowThreadProcessId(host, None)
    assert target != u.GetWindowThreadProcessId(u.GetForegroundWindow(), None)
    backup = (ct.c_ubyte * 256)()
    assert u.AttachThreadInput(tid, target, True)
    try:
        assert u.GetKeyboardState(backup)
        keys = (ct.c_ubyte * 256).from_buffer_copy(backup)
        keys[0x12], keys[0x11] = 0x80, 0
        assert u.SetKeyboardState(keys)
        message(pv, 0x201, 1, x + (y << 16))
    finally:
        u.SetKeyboardState(backup)
        assert u.AttachThreadInput(tid, target, False)
    # Refuse the application SetFocus during the synthetic button-up.
    u.EnableWindow(ed, False)
    try:
        message(pv, 0x202, 0, x + (y << 16))
    finally:
        u.EnableWindow(ed, True)
    assert u.GetForegroundWindow() != host


def sample(host, ed, work, out, repeat):
    area = area_of(ed)
    height = message(ed, 2279)
    width = area[2]
    frames, saves = [], {}
    start = time.perf_counter()
    while (t := time.perf_counter() - start) < 2.10:
        if repeat and .06 < t < 1.52:
            # WM_SYSKEYDOWN(VK_MENU), previous state and context bits both set.
            assert u.PostMessageW(ed, 0x104, 0x12, (1 << 30) | (1 << 29) | 1)
        check_display(host, work)
        assert visible_box(host, area) and u.GetForegroundWindow() != host
        pixels = grab(area)
        assert visible_box(host, area)

        def rgb(row):
            offset = ((row * height + height // 2) * width + width - 26) * 4
            return list(pixels[offset:offset + 3][::-1])

        frames.append(dict(seconds=round(t, 4), lines=[rgb(i) for i in range(3, 11)]))
        if .45 < t < .9:
            saves.setdefault("hold", pixels)
        if 1.43 < t < 1.65:
            saves.setdefault("fade", pixels)
        if t > 1.93:
            saves.setdefault("rest", pixels)
        time.sleep(.018)

    key = "held" if repeat else "released"
    for phase, pixels in saves.items():
        img = Image.frombytes("RGB", area[2:], pixels, "raw", "BGRX")
        img.save(out / f"{key}-{phase}.png")
    (out / f"{key}.json").write_text(json.dumps(frames), encoding="utf8")
    assert len(saves) == 3
    paper = frames[-1]["lines"][0]
    levels = []
    for f in frames:
        t, colors = f["seconds"], f["lines"]
        if t < .14:
            continue
        assert paper == colors[0] == colors[-1]  # Both sides of the display block.
        assert colors[1] != paper  # First row keeps the caret backdrop.
        assert all(c == colors[2] for c in colors[3:-1])  # Through the closing fence.
        level = sum(abs(a - b) for a, b in zip(colors[2], paper))
        levels.append((t, level))
        if t < 1.04:
            assert level > 40, (t, level)
        if t > 1.9:
            assert level == 0, (t, level)
    assert len(set(level for _, level in levels)) >= 5
    assert all(b <= a + 3 for (_, a), (_, b) in zip(levels, levels[1:]))
    print(key, len(frames), "frames, first clear", next(t for t, level in levels if not level))


def exercise(exe, out, work, theme):
    raw = SAMPLE.encode()
    with session(exe, out, SAMPLE, work, theme) as (child, host, ed, pv, log):
        assert u.GetDpiForWindow(host) == 96  # Fixed glyph locations in this fixture only.
        wait_until(lambda: event(log, "preview_graphics_drawn",
                   lambda row: row["details"]["count"] == 4), child, 5)
        time.sleep(.25)
        assert message(ed, 2189) >= 2 and message(ed, 2095) and message(ed, 2773)
        place(host, work, 1160, 720, True)
        wait_until(lambda: visible_box(host, area_of(host)), child, 3)
        time.sleep(.08)
        assert shot(host, "before", out)

        def expect(token, x, y):
            check_display(host, work)
            click(host, ed, pv, x, y)
            start = raw.rindex(token.encode())
            assert message(ed, 2008) == message(ed, 2009) == start
            details = event(log, "preview_source_jump")["details"]
            assert details["byte"] == start and details["end_byte"] == start + len(token.encode())

        expect(FORMULA, 210, 235)
        sample(host, ed, work, out, True)
        expect(SECOND, 210, 360)
        expect("$a+b$", 161, 411)
        time.sleep(.18)
        assert shot(host, "inline", out)
        expect(FORMULA, 210, 235)
        sample(host, ed, work, out, False)
        expect(FORMULA, 210, 235)
        time.sleep(.16)
        assert u.PostMessageW(ed, 0x100, 0x27, 1)  # Right must dismiss the overlay.
        time.sleep(.18)
        assert message(ed, 2008) == raw.index(FORMULA.encode()) + 1
        assert shot(host, "interrupt", out)
        image = Image.open(out / "interrupt.png")
        left, top, width, _ = area_of(ed)
        x0, y0, _, _ = area_of(host)
        x = left - x0 + width - 26
        y = top - y0
        height = message(ed, 2279)
        assert image.getpixel((x, y + height * 6 + 1)) == image.getpixel((x, y + height * 3 + 1))

        # Scintilla's internal focus flag draws the caret without activating the HWND.
        pos = raw.index(LONG.encode()) + 2 * len(LONG.encode())
        message(ed, 2160, pos, pos)
        message(ed, 2380, 1)
        try:
            time.sleep(.14)
            assert u.GetForegroundWindow() != host
            assert shot(host, "caret", out)
            y, h = message(ed, 2165, 0, pos), message(ed, 2279)
            assert h <= y < area_of(ed)[3] - h * 2, (y, h)
            assert message(ed, 2235, message(ed, 2166, pos)) >= 4
            region = area_of(ed)
            assert visible_box(host, region)
            image = Image.frombytes("RGB", region[2:], grab(region), "raw", "BGRX")
            paper, backdrop = [message(ed, n) for n in (2482, 2097)]
            for row, color in [(-1, paper), (0, backdrop), (1, paper)]:
                assert image.getpixel((image.width - 4, y + h * row + 1)) == tuple(color.to_bytes(3, "little"))
            message(ed, 2160, pos + 12, pos)
            time.sleep(.09)
            assert shot(host, "selection", out)
        finally:
            message(ed, 2380, 0)
        assert not message(ed, 2174) and not message(ed, 2159)
        print("PASS", theme, "formula, caret, wrapped row, selection and interruption", flush=True)


if __name__ == "__main__":
    work = secondary_display()
    print("secondary", work, flush=True)
    exe, out = map(lambda s: Path(s).resolve(), sys.argv[1:3])
    for theme in sys.argv[3:] or ["rose", "dark"]:
        exercise(exe, out / theme, work, theme)
