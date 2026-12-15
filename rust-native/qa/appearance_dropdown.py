"""Exercise the six appearance pickers in an isolated native window."""
import argparse
from ctypes import wintypes as w
from pathlib import Path
import time

from capture_hwnd import capture
from round2 import command, event, message, spawn
from round8_appearance import apply, begin, item, select_theme
from round10_workspace import close
from round13_scroll import bounds, point
from smoke import USER32, matching_window, wait_until


USER32.FindWindowExW.restype = w.HWND


def press(combo, double=False):
    r = bounds(combo)
    scale = USER32.GetDpiForWindow(combo) / 96
    xy = point(r.right - r.left - round(10 * scale), (r.bottom - r.top) // 2)
    start = time.perf_counter()
    message(combo, 0x203 if double else 0x201, 1, xy)
    message(combo, 0x202, 0, xy)
    return message(combo, 0x157), round((time.perf_counter() - start) * 1000, 2)


def check(child, settings, out, theme):
    command(settings, 431)
    time.sleep(.2)
    for field in (402, 404, 403, 405, 425, 426):
        combo = item(settings, field)
        result = [press(combo, i % 2) for i in range(8)]
        print(field, result, flush=True)
        assert [s for s, _ in result] == [1, 0] * 4
        assert press(combo)[0]
        popup = matching_window(child.pid, "Static")
        assert popup and USER32.IsWindowVisible(popup)
        time.sleep(.1)
        assert capture(popup, out / f"{theme}-{field}.png"), (field,message(combo, 0x157), popup, matching_window(child.pid, "Static"))
        assert capture(settings, out / f"{theme}-{field}-fields.png")
        assert not press(combo, True)[0]
        assert not matching_window(child.pid, "Static")

    combo = item(settings, 402)
    assert press(combo)[0]
    popup = matching_window(child.pid, "Static")
    scale = USER32.GetDpiForWindow(combo) / 96
    r = bounds(popup)
    x = r.right - r.left - round(7 * scale)
    y = round(14 * scale)
    for _ in range(message(combo, 0x146) // 3 + 1):
        message(popup, 0x20a, 120 << 16)
    message(popup, 0x201, 1, point(x, y))
    message(popup, 0x200, 1, point(x, r.bottom - r.top - 1))
    message(popup, 0x202, 0, point(x, r.bottom - r.top - 1))
    time.sleep(.1)
    assert capture(popup, out / f"{theme}-end.png"), (message(combo, 0x157), popup, matching_window(child.pid, "Static"))
    message(popup, 0x201, 1, point(round(25 * scale), round(230 * scale)))
    assert not message(combo, 0x157)
    assert message(combo, 0x147) == message(combo, 0x146) - 1
    assert press(combo)[0]
    popup = matching_window(child.pid, "Static")
    for _ in range(4):
        message(popup, 0x20a, 30 << 16)
    message(popup, 0x201, 1, point(round(25 * scale), round(230 * scale)))
    assert message(combo, 0x147) == message(combo, 0x146) - 4

    edit = USER32.FindWindowExW(combo, None, "Edit", None)

    def key(code):
        assert USER32.PostMessageW(edit, 0x100, code, 1)

    key(0x73)
    wait_until(lambda: message(combo, 0x157), child)
    key(0x24)
    key(0x28)
    key(0x0d)
    wait_until(lambda: not message(combo, 0x157), child)
    assert message(combo, 0x147) == 1
    assert press(combo)[0]
    key(0x1b)
    wait_until(lambda: not message(combo, 0x157), child)
    assert message(combo, 0x147) == 1
    assert press(combo)[0]
    key(9)
    wait_until(lambda: not message(combo, 0x157), child)
    # Exercise the queued mouse path used by IsDialogMessage too.
    for kind, expected in [(0x201, 1), (0x203, 0), (0x201, 1)]:
        r = bounds(combo)
        xy = point(r.right - r.left - round(10 * scale), (r.bottom - r.top) // 2)
        assert USER32.PostMessageW(combo, kind, 1, xy)
        assert USER32.PostMessageW(combo, 0x202, 0, xy)
        wait_until(lambda: message(combo, 0x157) == expected, child)
    key(0x1b)
    wait_until(lambda: not message(combo, 0x157), child)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    doc = out / "sample.md"
    doc.write_text("# WIMD", encoding="utf8")
    child, host, _, _, log = spawn(args.exe.resolve(), out, doc)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        settings = begin(child, host)
        check(child, settings, out, "light")
        select_theme(settings, 2)
        apply(child, settings, log)
        check(child, settings, out, "dark")
        command(settings, 2)
        print("six fields, toggle, drag, wheel, keyboard and escape passed")
    finally:
        close(child, host, out)


if __name__ == "__main__":
    main()
