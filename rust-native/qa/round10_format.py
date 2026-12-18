"""Native formatting buttons, actual Scintilla bytes, focus, undo and menus."""
import sys
import time
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from round2 import command, event, message, spawn, terminal
from round2_dialogs import file_dialog
from round6_editing import USER32, focus_of, selected
from round8_appearance import apply, begin, select_theme
from round12_navigation import shot
from round21_flicker import box_of
import ctypes as ct
from smoke import matching_window, wait_until


def check_caption(child, host, panel):
    # Compare against the normal window's visible top, excluding invisible borders.
    hwnd = w.HWND(host)
    frame = w.RECT()
    assert ct.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, ct.byref(frame), 16) == 0
    normal = box_of(panel)[1] - frame.top
    USER32.ShowWindow(hwnd, 3)
    wait_until(lambda: USER32.IsZoomed(hwnd), child)
    assert ct.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, ct.byref(frame), 16) == 0
    assert box_of(panel)[1] - frame.top == normal
    dpi = USER32.GetDpiForWindow(hwnd)
    height = sum(USER32.GetSystemMetricsForDpi(i, dpi) for i in (4, 33, 92))

    def point(dx, y):
        return ((frame.right - round(dx * dpi / 96)) & 65535) | (((frame.top + y) & 65535) << 16)

    def press(dx, hit, cancel=False):
        pt = point(dx, height - 1)
        message(host, 161, hit, pt)
        x = frame.right - frame.left - round(dx * dpi / 96)
        message(host, 514, 0, x | ((height + 8 if cancel else height - 1) << 16))

    for dx, hit in [(23, 20), (69, 9), (115, 8)]:
        assert all(message(host, 132, 0, point(dx, y)) == hit for y in range(height))
        assert message(host, 132, 0, point(dx, height)) == 1
    press(23, 20, cancel=True)
    assert USER32.IsZoomed(hwnd)
    press(115, 8)
    wait_until(lambda: USER32.IsIconic(hwnd), child)
    USER32.ShowWindow(hwnd, 9)
    wait_until(lambda: USER32.IsZoomed(hwnd), child)
    press(69, 9)
    wait_until(lambda: not USER32.IsZoomed(hwnd), child)
    USER32.ShowWindow(hwnd, 3)
    wait_until(lambda: USER32.IsZoomed(hwnd), child)
    middle = point(250, height // 2)
    assert message(host, 132, 0, middle) == 2
    message(host, 163, 2, middle)
    wait_until(lambda: not USER32.IsZoomed(hwnd), child)
    print("PASS caption hit bounds, cancel, minimize, restore and double-click", flush=True)


def main(exe, out):
    USER32.SetProcessDpiAwarenessContext(w.HANDLE(-4))
    out.mkdir(parents=True, exist_ok=False)
    fixture = out / "format.md"
    token = "中文🙂"
    rest = "\r\n\r\n1. 第一项\r\n2. 第二项\r\n"
    source = token + rest
    fixture.write_bytes(source.encode())
    picture = out / "图片.png"
    Image.new("RGB", (18, 16), "#26ac99").save(picture)
    child, host, editor, preview, log = spawn(exe, out, fixture)

    def control(index):
        return USER32.GetDlgItem(host, 300 + index)

    def body():
        # An asynchronous Enter can move a UTF-8 boundary mid-read. Discard
        # that sample before decoding, but still fail for stable invalid text.
        for _ in range(3):
            length = message(editor, 2006)
            data = bytes(message(editor, 2007, i) & 255 for i in range(length))
            if length == message(editor, 2006):
                return data.decode()
        raise AssertionError("Editor kept changing during the sample")

    def press(index):
        button = control(index)
        assert USER32.IsWindowVisible(button), index
        # BM_CLICK lets the control process press and release together.
        if index in (13, 16, 18, 20):
            assert USER32.PostMessageW(button, 245, 0, 0)
        else:
            message(button, 245)

    def menu(*keys):
        wait_until(lambda: matching_window(child.pid, "#32768"), child, 3)
        for key in keys:
            assert USER32.PostMessageW(host, 256, key, 1)
            time.sleep(0.07)

    def undo():
        message(editor, 2176)
        assert body() == source
        assert not message(editor, 2159)

    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        assert USER32.MoveWindow(host, 24, 24, 1300, 730, True)
        panel = USER32.GetDlgItem(host, 157)
        splitter = USER32.GetDlgItem(host, 158)
        toggle = USER32.GetDlgItem(host, 153)

        def check_docked():
            x, y, width, _ = box_of(panel)
            first, top, _, _ = box_of(control(0))
            assert box_of(splitter)[1] == y <= top < y + box_of(control(0))[3]
            assert x + width <= first < x + width + 40
            assert abs(first - box_of(editor)[0]) <= 3
            return first

        check_caption(child, host, panel)
        initial = check_docked()
        message(splitter, 513, 1, (15 << 16) + 3)
        message(splitter, 512, 1, (15 << 16) + 55)
        message(splitter, 514, 0, (15 << 16) + 3)
        assert check_docked() > initial
        message(toggle, 245)
        assert not USER32.IsWindowVisible(panel)
        assert box_of(control(0))[0] < initial
        tx, ty, tw, _ = box_of(toggle)
        assert tx + tw <= box_of(control(0))[0] and tx + tw <= box_of(editor)[0]
        assert abs(ty - box_of(control(0))[1]) <= 3
        assert not USER32.IsWindowVisible(splitter)
        shot(host, out / "collapsed.png")
        message(toggle, 245)
        check_docked()
        assert all(USER32.IsWindowVisible(control(i)) for i in range(20))
        shot(host, out / "split.png")
        results = {n: "#" * (n + 1) + " " + token for n in range(6)}
        results.update({6: "**中文🙂**", 7: "*中文🙂*", 8: "~~中文🙂~~", 9: "> 中文🙂",
                        10: "`中文🙂`", 11: "```\r\n中文🙂\r\n```", 12: "[中文🙂](https://)",
                        14: "- 中文🙂", 15: "1. 中文🙂", 17: "- [ ] 中文🙂", 19: "---"})
        for index, expected in results.items():
            message(editor, 2160, len(token.encode()), 0)
            press(index)
            wait_until(lambda: message(editor, 2159), child, 3)
            assert body() == expected + rest, (index, body())
            assert focus_of(host) == editor
            if index in (6, 7, 8, 10, 11, 12):
                start = expected.encode().index(token.encode())
                assert selected(editor) == (start + len(token.encode()), start)
            undo()
        print("17 text actions passed", flush=True)
        for index, prefix in [(14, "- "), (15, "2. "), (17, "- [ ] ")]:
            message(editor, 2160, 0, len(token.encode()))
            press(index)
            wait_until(lambda: message(editor, 2159), child, 3)
            line = body().split("\r\n")[0]
            end = len(line.encode())
            message(editor, 2160, end, end)
            for suffix in [prefix, ""]:
                assert USER32.PostMessageW(editor, 256, 13, 1)
                wait_until(lambda: body() == line + "\r\n" + suffix + rest, child, 3)
                pos = end + 2 + len(suffix)
                assert selected(editor) == (pos, pos)
            message(editor, 2176)
            assert body() == line + "\r\n" + prefix + rest
            message(editor, 2176)
            assert body() == line + rest
            undo()
        print("PASS list Enter, exit and undo", flush=True)
        message(editor, 2160, 0, len(token.encode()))
        def picker():
            def visible():
                hwnd = matching_window(child.pid, "WimdFormatPicker")
                return hwnd if hwnd and USER32.IsWindowVisible(hwnd) else None
            return wait_until(visible, child)

        def key(popup, code):
            assert USER32.PostMessageW(popup, 256, code, 1)
            time.sleep(.08)

        press(18)
        popup = picker()
        message(popup, 512, 0, 113 | (100 << 16))
        time.sleep(.08)
        shot(popup, out / "grid.png")
        message(popup, 512, 0, 31 | (66 << 16))
        time.sleep(.08)
        shot(popup, out / "grid-shrunk.png")
        key(popup, 27)
        assert body() == source
        press(18)
        popup = picker()
        key(popup, 13)
        wait_until(lambda: message(editor, 2159), child, 3)
        assert body() == "| 列 1 | 列 2 |\r\n| --- | --- |\r\n| 内容 | 内容 |" + rest, body()
        undo()
        message(editor, 2160, 0, len(token.encode()))
        press(18)
        popup = picker()
        dpi = USER32.GetDpiForWindow(w.HWND(popup))
        pos = (64 * dpi // 96) | ((112 * dpi // 96) << 16)
        message(popup, 513, 1, pos)
        message(popup, 514, 0, pos)
        wait_until(lambda: message(editor, 2159), child, 3)
        assert body().startswith("| 列 1 | 列 2 | 列 3 |") and body().count("内容") == 9, body()
        undo()
        message(editor, 2160, 0, len(token.encode()))
        press(18)
        popup = picker()
        width, height = box_of(popup)[2:]
        edge = (width - 18 * dpi // 96) | ((height - 42 * dpi // 96) << 16)
        message(popup, 513, 1, edge)
        message(popup, 514, 0, edge)
        wait_until(lambda: message(editor, 2159), child)
        table = body()
        assert "列 12 |" in table and table.count("内容") == 19 * 12
        undo()
        press(16)
        popup = picker()
        wait_until(lambda: USER32.IsWindowVisible(popup), child)
        message(USER32.GetDlgItem(popup, 11), 245)
        message(USER32.GetDlgItem(popup, 22), 245)
        for index in [10, 11, 22, 24]:
            assert message(USER32.GetDlgItem(popup, index), 240) == int(index in (11, 22))
        time.sleep(.15)
        shot(popup, out / "styles.png")
        message(USER32.GetDlgItem(popup, 1), 245)
        time.sleep(.18)
        assert body() == source
        shot(host, out / "numbering.png")
        message(editor, 2160, 0, 0)
        broken = out / "broken.png"
        broken.write_bytes(b"not-a-png")
        press(13)
        file_dialog(child, broken)
        failed = wait_until(lambda: event(log, "image_import_finished"), child)
        assert not failed["details"]["success"] and body() == source
        assert not (out / "img").exists()
        press(13)
        file_dialog(child, picture)
        wait_until(lambda: message(editor, 2159), child, 4)
        stored, = (out / "img").glob("*.png")
        assert stored.read_bytes() == picture.read_bytes()
        assert body() == f"![图片](./img/{stored.name})" + source
        undo()
        command(host, 123)
        wait_until(lambda: not USER32.IsWindowVisible(control(0)), child)
        command(host, 122)
        wait_until(lambda: USER32.IsWindowVisible(control(0)), child)
        command(host, 171)
        wait_until(lambda: USER32.IsWindowVisible(USER32.GetDlgItem(host, 181)), child)
        shot(host, out / "find.png")
        message(editor, 2160, len(token.encode()), 0)
        press(6)
        wait_until(lambda: message(editor, 2159), child)
        assert body() == "**中文🙂**" + rest
        assert USER32.IsWindowVisible(USER32.GetDlgItem(host, 181))
        assert focus_of(host) == editor
        undo()
        command(host, 321)
        wait_until(lambda: not USER32.IsWindowVisible(control(0)), child)
        command(host, 321)
        wait_until(lambda: USER32.IsWindowVisible(control(0)), child)
        command(host, 205)
        settings = begin(child, host)
        select_theme(settings, 8)
        assert apply(child, settings, log, close=True)["palette"] == "midnight"
        shot(host, out / "dark.png")
        assert USER32.MoveWindow(host, 24, 24, 570, 630, True)
        wait_until(lambda: USER32.IsWindowVisible(control(20)), child)
        shot(host, out / "narrow.png")
        message(toggle, 245)
        assert USER32.IsWindowVisible(panel)
        x, y, width, _ = box_of(panel)
        assert box_of(control(20))[0] >= x + width
        if USER32.IsWindowVisible(control(0)):
            assert box_of(control(0))[0] >= x + width
        message(toggle, 245)
        command(host, 171)
        wait_until(lambda: USER32.IsWindowVisible(USER32.GetDlgItem(host, 181)), child)
        shot(host, out / "narrow-find.png")
        command(host, 205)
        wait_until(lambda: focus_of(host) == editor, child)
        press(20)
        menu(38, 38, 13)
        popup = picker()
        shot(popup, out / "grid-dark.png")
        key(popup, 27)
        assert body() == source
        press(20)
        menu(38, 13)
        wait_until(lambda: message(editor, 2159), child, 3)
        assert "---" in body()
        undo()
        print("PASS table, image, numbering, modes, find, overflow")
        USER32.ShowWindow(w.HWND(host), 3)
        wait_until(lambda: USER32.IsZoomed(w.HWND(host)), child)
        area = w.RECT()
        assert USER32.GetClientRect(w.HWND(host), ct.byref(area))
        message(host, 161, 20, 0)
        message(host, 514, 0, (area.right - 5) | (10 << 16))
        assert child.wait(timeout=4) == 0
        print("PASS maximized close")
    finally:
        if child.poll() is None and matching_window(child.pid, "#32768"):
            USER32.PostMessageW(host, 31, 0, 0)
        if child.poll() is None:
            if message(editor, 2159):
                message(editor, 2176)
            USER32.PostMessageW(host, 16, 0, 0)
        assert terminal(child, out) == 0


if __name__ == "__main__":
    main(*[Path(p).resolve() for p in sys.argv[1:]])
