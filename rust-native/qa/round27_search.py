"""Verify literal source and rendered searches through native controls."""
import ctypes as ct
import sys
import time
from ctypes import wintypes as w
from pathlib import Path

from round2 import command, event, message, spawn, terminal
from round6_editing import focus_of, set_text, text
from round8_appearance import apply, begin, select_theme
from round12_navigation import shot
from smoke import USER32, wait_until


def main(exe, out):
    USER32.SetProcessDpiAwarenessContext(w.HANDLE(-4))
    out.mkdir(parents=True, exist_ok=False)
    fixture = out / "search.md"
    source = ("# 中文查找\n\n🙂语音**处理** [文档](https://hidden.example)\n\n"
              "|名称|说明|\n|---|---|\n|输入|语音处理|\n\n"
              "```txt\n语音处理\n" + "long line " * 60 + "farToken\n" + "line\n" * 55 + "lastToken\n```\n")
    fixture.write_bytes(source.encode())
    child, host, editor, preview, log = spawn(exe, out, fixture)

    def control(number):
        return USER32.GetDlgItem(host, number)

    def click(number):
        wait_until(lambda: USER32.IsWindowVisible(control(number)), child)
        message(control(number), 0xF5)

    def check(expected):
        wait_until(lambda: text(control(188)) == expected, child, 4)
        time.sleep(0.12)

    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        command(host, 171)
        query = wait_until(lambda: control(180), child)
        value = wait_until(lambda: control(181), child)
        wait_until(lambda: focus_of(host) == query, child)

        def height(hwnd):
            rect = w.RECT()
            assert USER32.GetWindowRect(hwnd, ct.byref(rect))
            return rect.bottom - rect.top

        def check_rows():
            columns = []
            for ids in ((180, 208, 184), (181, 206, 207)):
                field, left, right = (w.RECT() for _ in ids)
                for number, rect in zip(ids, (field, left, right)):
                    assert USER32.GetWindowRect(control(number), ct.byref(rect))
                assert field.right < left.left < left.right <= right.left
                assert left.top == right.top and left.bottom == right.bottom
                assert abs(field.top + field.bottom - left.top - left.bottom) <= 2
                columns.append((field.left, field.right, left.left, right.left))
            assert columns[0] == columns[1]

        check_rows()
        shot(host, out / "rows.png")
        single = height(query)
        panel = control(201)

        def origin():
            rect = w.RECT()
            assert USER32.GetWindowRect(panel, ct.byref(rect))
            return rect.left, rect.top

        old = origin()
        message(panel, 0x201, 1, (30 << 16) + 8)
        message(panel, 0x200, 1, (160 << 16) + 148)
        message(panel, 0x202, 0, (30 << 16) + 8)
        moved = origin()
        assert moved[0] > old[0] + 120 and moved[1] > old[1] + 110
        assert focus_of(host) == query
        # Losing mouse capture must restore the live controls and the caret.
        message(panel, 0x201, 1, (30 << 16) + 8)
        message(panel, 0x200, 1, (50 << 16) + 28)
        message(panel, 0x001F)  # WM_CANCELMODE
        moved = origin()
        assert moved[0] > old[0] and moved[1] > old[1]
        assert focus_of(host) == query
        click(208)
        set_text(query, "(")
        check("正则有误")
        set_text(query, r"^line$")
        wait_until(lambda: text(control(188)).endswith("/55"), child)
        for n in (182, 183, 183):
            click(n)
            assert origin() == moved
        shot(host, out / "regex-drag.png")
        click(208)
        check("无匹配")
        set_text(query, "line\r\n" * 6 + "line")
        set_text(value, "第一行\r\n第二行\r\n第三行")
        wait_until(lambda: height(query) == single * 5, child)
        assert height(value) == single * 3
        wait_until(lambda: text(control(188)).endswith("/7"), child)
        shot(host, out / "multiline.png")
        from smoke import WNDENUMPROC
        tips = []

        @WNDENUMPROC
        def collect(hwnd, _):
            pid = w.DWORD()
            USER32.GetWindowThreadProcessId(hwnd, ct.byref(pid))
            if pid.value == child.pid:
                name = ct.create_unicode_buffer(256)
                USER32.GetClassNameW(hwnd, name, 256)
                if name.value == "tooltips_class32":
                    tips.append(message(hwnd, 1037))  # TTM_GETTOOLCOUNT
            return True

        USER32.EnumWindows(collect, 0)
        check_rows()
        assert 12 in tips
        assert text(control(206)) == "替换" and text(control(207)) == "全部替换"
        set_text(query, "line\r\nlastToken")
        check("1/1")
        assert height(query) == 2 * single
        click(207)
        try:
            expected = source.replace("line\nlastToken", "第一行\n第二行\n第三行")
            wait_until(lambda: message(editor, 2006) == len(expected.encode()), child)
            command(host, 103)
            wait_until(lambda: fixture.read_bytes() == expected.encode(), child)
        finally:
            message(editor, 2176)
            command(host, 103)
        wait_until(lambda: fixture.read_bytes() == source.encode(), child)
        set_text(value, "")
        set_text(query, "")
        assert height(value) == single and height(query) == single
        click(205)
        command(host, 123)
        command(host, 170)
        wait_until(lambda: focus_of(host) == query, child)
        set_text(query, "中文查找\r\n\r\n🙂语音处理")
        check("1/1")
        shot(host, out / "preview-lines.png")
        click(208)
        set_text(query, "语音.理")
        check("1/3")
        click(208)
        check("无匹配")
        query = wait_until(lambda: control(180), child)
        assert not USER32.IsWindowVisible(editor)
        assert not USER32.IsWindowVisible(control(203))
        for term in ("语音**处理**", "hidden.example"):
            set_text(query, term)
            check("无匹配")
        set_text(query, "语音处理")
        check("1/3")
        shot(host, out / "preview.png")
        assert USER32.PostMessageW(query, 0x100, 0x72, 0)
        check("2/3")
        click(182)
        check("1/3")
        command(host, 121)
        click(202)
        check("1/2")
        set_text(query, "语音**处理**")
        check("1/1")
        shot(host, out / "source.png")
        click(203)
        check("无匹配")
        assert text(query) == "语音**处理**"
        assert not USER32.IsWindowVisible(control(204))
        set_text(query, "语音处理")
        check("1/3")
        shot(host, out / "split.png")
        for token in ("farToken", "lastToken"):
            set_text(query, token)
            check("1/1")
            shot(host, out / (token + ".png"))
        click(205)
        wait_until(lambda: focus_of(host) == preview, child)
        settings = begin(child, host)
        select_theme(settings, 8)
        assert apply(child, settings, log, close=True)["palette"] == "midnight"
        command(host, 123)
        command(host, 170)
        wait_until(lambda: focus_of(host) == query, child)
        set_text(query, "语音处理")
        wait_until(lambda: text(control(188)).endswith("/3"), child)
        command(host, 171)
        wait_until(lambda: USER32.IsWindowVisible(control(181)), child)
        wait_until(lambda: text(control(188)).endswith("/2"), child)
        shot(host, out / "replace-dark.png")
        click(203)
        wait_until(lambda: text(control(188)).endswith("/3"), child)
        assert USER32.MoveWindow(host, 30, 30, 760, 610, True)
        time.sleep(0.18)
        shot(host, out / "narrow-dark.png")
        command(host, 122)
        wait_until(lambda: text(control(188)).endswith("/2"), child)
        assert not USER32.IsWindowVisible(control(202))
        assert not message(editor, 2159)
        # A passive recount must not pull a writer back to the first match.
        message(editor, 2160, message(editor, 2006), message(editor, 2006))
        message(editor, 2169)
        message(editor, 2329)  # SCI_NEWLINE
        try:
            time.sleep(0.35)
            assert message(editor, 2152) > 10
            assert text(control(188)).endswith("/2")
        finally:
            message(editor, 2176)
        wait_until(lambda: not message(editor, 2159), child)
        print("PASS multiline, tooltips, literal search, scopes, F3, Esc focus, table, code, dark, narrow")
    finally:
        USER32.PostMessageW(host, 0x10, 0, 0)
        assert terminal(child, out) == 0


if __name__ == "__main__":
    main(*[Path(p).resolve() for p in sys.argv[1:]])
