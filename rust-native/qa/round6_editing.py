"""Exercise the native find bar, formatting, undo and save through window messages."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from capture_hwnd import capture
from round2 import command, event, message, spawn, terminal
from smoke import USER32, wait_until


class ThreadInfo(ct.Structure):
    _fields_ = [("size", w.DWORD), ("flags", w.DWORD), ("active", w.HWND),
                ("focus", w.HWND), ("capture", w.HWND), ("menu", w.HWND),
                ("move_size", w.HWND), ("caret", w.HWND), ("rect", w.RECT)]


USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND
USER32.GetGUIThreadInfo.argtypes = (w.DWORD, ct.POINTER(ThreadInfo))
USER32.GetDpiForWindow.argtypes = (w.HWND,)
USER32.GetDpiForWindow.restype = w.UINT
USER32.MonitorFromWindow.argtypes = (w.HWND, w.DWORD)
USER32.MonitorFromWindow.restype = w.HANDLE
MONITOR_CALLBACK = ct.WINFUNCTYPE(w.BOOL, w.HANDLE, w.HDC, ct.POINTER(w.RECT), w.LPARAM)
USER32.EnumDisplayMonitors.argtypes = (w.HDC, ct.POINTER(w.RECT), MONITOR_CALLBACK, w.LPARAM)
USER32.SetProcessDpiAwarenessContext.argtypes = (w.HANDLE,)


def focus_of(host):
    info = ThreadInfo()
    info.size = ct.sizeof(info)
    assert USER32.GetGUIThreadInfo(USER32.GetWindowThreadProcessId(host, None), ct.byref(info))
    return info.focus


def text(hwnd):
    buffer = ct.create_unicode_buffer(message(hwnd, 0x000E) + 1)
    message(hwnd, 0x000D, len(buffer), ct.addressof(buffer))
    return buffer.value


def set_text(hwnd, value):
    buffer = ct.create_unicode_buffer(value)
    message(hwnd, 0x000C, 0, ct.addressof(buffer))


def selected(editor):
    return message(editor, 2009), message(editor, 2008)


def cross_display(child, host, query, count):
    current = USER32.MonitorFromWindow(host, 2)
    dpi = USER32.GetDpiForWindow(host)
    alternatives = []

    @MONITOR_CALLBACK
    def visit(monitor, _, rectangle, __):
        if monitor != current:
            view = rectangle.contents
            alternatives.append((monitor, view.left, view.top))
        return True

    assert USER32.EnumDisplayMonitors(None, None, visit, 0)
    if not alternatives:
        return [dpi]
    monitor, x, y = alternatives[0]
    assert USER32.MoveWindow(host, x + 30, y + 40, 570, 630, True)
    wait_until(lambda: USER32.MonitorFromWindow(host, 2) == monitor, child)
    assert USER32.IsWindowVisible(query)
    set_text(query, "中文🙂")
    wait_until(lambda: text(count).endswith("/2"), child)
    return [dpi, USER32.GetDpiForWindow(host)]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    USER32.SetProcessDpiAwarenessContext(w.HANDLE(-4))
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    fixture = out / "中文查找替换.md"
    source = "# 编辑验证\r\n\r\n甲 [x] 中文🙂\r\n乙 [X] 中文🙂\r\n"
    original = b"\xef\xbb\xbf" + source.encode()
    fixture.write_bytes(original)
    child, host, editor, preview, log = spawn(args.exe.resolve(), out, fixture)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        command(host, 171)
        query = wait_until(lambda: USER32.GetDlgItem(host, 180), child)
        count = wait_until(lambda: USER32.GetDlgItem(host, 188), child)
        value = wait_until(lambda: USER32.GetDlgItem(host, 181), child)
        wait_until(lambda: focus_of(host) == query, child)
        set_text(value, "$1中文🙂")
        for term in ("私有的测试查找词", "甲", "[x]"):
            set_text(query, term)
        wait_until(lambda: text(count).endswith("/2"), child)
        assert not message(editor, 2159)

        # Click the case toggle and use Enter in the search Edit. The main
        # message loop dispatches the posted key to the same shortcut as input.
        message(USER32.GetDlgItem(host, 184), 0x00F5)
        wait_until(lambda: text(count) == "1/1", child)
        message(USER32.GetDlgItem(host, 184), 0x00F5)
        wait_until(lambda: text(count).endswith("/2"), child)
        message(editor, 2160, 0, 0)
        assert USER32.PostMessageW(query, 0x0100, 0x0D, 0)
        a = source.encode().index(b"[x]")
        b = source.encode().index(b"[X]")
        wait_until(lambda: selected(editor) == (b, b + 3), child)
        command(host, 182)
        wait_until(lambda: selected(editor) == (a, a + 3), child)
        command(host, 182)
        wait_until(lambda: selected(editor) == (b, b + 3), child)
        command(host, 183)
        wait_until(lambda: selected(editor) == (a, a + 3), child)
        assert capture(host, out / "查找替换.png")

        button = USER32.GetDlgItem(host, 206)
        assert USER32.IsWindowVisible(button)
        message(button, 0x00F5)
        one = source.replace("[x]", "$1中文🙂", 1)
        wait_until(lambda: message(editor, 2006) == len(one.encode()), child)
        wait_until(lambda: text(count) == "1/1", child)
        message(editor, 2176)
        wait_until(lambda: not message(editor, 2159), child)
        wait_until(lambda: text(count).endswith("/2"), child)

        button = USER32.GetDlgItem(host, 207)
        assert USER32.IsWindowVisible(button)
        message(button, 0x00F5)
        replaced = source.replace("[x]", "$1中文🙂").replace("[X]", "$1中文🙂")
        wait_until(lambda: message(editor, 2006) == len(replaced.encode()), child)
        command(host, 103)
        wait_until(lambda: fixture.read_bytes() == b"\xef\xbb\xbf" + replaced.encode(), child)
        message(editor, 2176)
        wait_until(lambda: message(editor, 2006) == len(source.encode()), child)
        command(host, 103)
        wait_until(lambda: fixture.read_bytes() == original, child)

        assert USER32.MoveWindow(host, 24, 24, 570, 630, True)
        wait_until(lambda: USER32.IsWindowVisible(query) and USER32.IsWindowVisible(value), child)
        assert capture(host, out / "窄窗查找替换.png")
        display_dpi = cross_display(child, host, query, count)
        assert USER32.PostMessageW(query, 0x0100, 0x1B, 0)
        wait_until(lambda: focus_of(host) == editor and not USER32.IsWindowVisible(query), child)

        token = "中文🙂".encode()
        start = source.encode().index(token)
        end = start + len(token)
        message(editor, 2160, end, start)
        command(host, 172)
        wait_until(lambda: selected(editor) == (end + 2, start + 2), child)
        command(host, 172)
        wait_until(lambda: selected(editor) == (end, start), child)
        message(editor, 2176)
        wait_until(lambda: message(editor, 2006) == len(source.encode()) + 4, child)
        message(editor, 2176)
        wait_until(lambda: not message(editor, 2159), child)
        assert fixture.read_bytes() == original
        assert "私有的测试查找词" not in log.read_text(encoding="utf-8")
        assert "$1中文" not in log.read_text(encoding="utf-8")
        evidence = {"literal_unicode_search_and_wrap": True, "match_case": True,
                    "single_and_all_replace": True, "replace_all_single_undo": True,
                    "preserved_crlf_and_bom": True, "format_toggle_reverse_selection_and_undo": True,
                    "narrow_find_bar_escape_focus": True, "search_log_excludes_tokens": True,
                    "display_dpi": display_dpi, "cross_display_find": len(display_dpi) == 2}
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
