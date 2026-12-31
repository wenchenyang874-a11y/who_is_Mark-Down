"""Run WIMD's modal UI on an unshown Windows desktop, always on secondary work area."""
import ctypes as ct
from ctypes import wintypes as w
import os, time, sys, subprocess
from pathlib import Path
from contextlib import contextmanager
import json

from source_style import secondary_display, place, check_display, message, event, wait_until, box, capture
from smoke import matching_window, USER32, records
from round2 import command
from round6_editing import set_text, text as label
from batch17 import drop

u = USER32
k = ct.WinDLL("kernel32", use_last_error=True)
u.CreateDesktopW.argtypes = [w.LPCWSTR, w.LPCWSTR, w.LPVOID, w.DWORD, w.DWORD, w.LPVOID]
u.CreateDesktopW.restype = w.HANDLE
u.SetThreadDesktop.argtypes = [w.HANDLE]
name = "WimdJumpQA"+str(os.getpid())

class Info(ct.Structure):
    _fields_ = [('cb', w.DWORD), ('reserved', w.LPWSTR), ('desktop', w.LPWSTR), ('title', w.LPWSTR),
              ('sizing', w.DWORD*7), ('flags', w.DWORD), ('show', w.WORD), ('n', w.WORD),
              ('data', w.LPVOID), ('files', w.HANDLE*3)]

class Child(ct.Structure):
    _fields_ = [('process', w.HANDLE), ('thread', w.HANDLE), ('pid', w.DWORD), ('tid', w.DWORD)]

    def poll(self):
        value = w.DWORD()
        assert k.GetExitCodeProcess(w.HANDLE(self.process), ct.byref(value))
        return None if value.value == 259 else value.value

@contextmanager
def session(exe, out, text, work, theme="rose", mode="split", *, family=None):
    state = out/'state'
    state.mkdir(parents=True, exist_ok=False)
    (state/"window.json").write_text(json.dumps(dict(mode=mode, open_mode=mode, width=1080, height=705, sidebar="recent", sidebar_visible=True)), encoding="utf8")
    appearance = dict(theme=theme)
    if family:
        appearance["editor"] = dict(family=family, points=12)
    (state/"appearance.json").write_text(json.dumps(appearance), encoding="utf8")
    log = out/'run.jsonl'
    doc = out/'录音笔记.md'
    doc.write_bytes(text.encode())
    cmdline = ct.create_unicode_buffer(subprocess.list2cmdline([str(exe), '--state-dir', str(state), '--log', str(log), str(doc)]))
    info = Info(cb=ct.sizeof(Info), desktop=name, flags=1, show=0)
    child = Child()
    if not k.CreateProcessW(str(exe), cmdline, None, None, False, 0, None, None, ct.byref(info), ct.byref(child)):
        raise ct.WinError(ct.get_last_error())
    host = None
    try:
        host = wait_until(lambda: matching_window(child.pid, 'WimdNativeProbe'), child, 5)
        wait_until(lambda: event(log, 'window_shown'), child, 5)
        assert not u.IsWindowVisible(host)
        place(host, work, 1160, 720)
        ed = wait_until(lambda: u.FindWindowExW(host, None, 'Scintilla', None), child)
        pv = wait_until(lambda: u.FindWindowExW(host, None, 'WimdNativeProbePreview', None), child)
        wait_until(lambda: message(ed, 2006) == len(text.encode()), child)
        wait_until(lambda: event(log, 'preview_first_draw') if mode != 'editor' else event(log, 'source_styled'), child)
        check_display(host, work)
        # The clicks below target glyphs at fixed DIPs in this synthetic file.
        # Never use them at another scale or on a different display.
        assert u.GetDpiForWindow(host) == 96, "This fixture requires a 100% secondary display"
        yield child, host, ed, pv, log
        assert doc.read_bytes() == text.encode()
    finally:
        if child.poll() is None and host:
            dlg = matching_window(child.pid, "#32770")
            if dlg:
                command(dlg, 2)
            u.PostMessageW(host, 0x1f, 0, 0)
            u.PostMessageW(host, 0x10, 0, 0)
        if k.WaitForSingleObject(w.HANDLE(child.process), 2200) != 0:
            k.TerminateProcess(w.HANDLE(child.process), 3)
        code = child.poll()
        for handle in [child.thread, child.process]:
            k.CloseHandle(w.HANDLE(handle))
        if not sys.exc_info()[0]:
            assert code == 0, code

text = ("# 录音笔记\r\n\r\n第一段中文🙂测试，**重要文字**，再次重要文字。\r\n\r\n"
        "- [ ] 任务测试\r\n\r\n[章节链接](#设备清单)\r\n\r\n")
text += ("录音笔记　这是一段中文。\r\n\r\n" * 44 + "## 设备清单\r\n\r\n"
         + "设备信息\r\n\r\n" * 24 + "## 设备清单\r\n\r\n" + "收尾\r\n\r\n" * 32)
paragraph = "跨屏长段落，中文🙂和 English。"
text += paragraph * 54 + "\r\n" + "段落之后\r\n" * 52


def exercise(exe, work, theme, mode, out):
    with session(exe, out, text, work, theme, mode) as (child, host, ed, pv, log):

        def handle():
            return matching_window(child.pid,"#32770")

        def item(h, i):
            return u.GetDlgItem(h, i)

        def sel():
            return (message(ed, 2009), message(ed, 2008), message(ed, 2152))

        def loc(pos):
            return message(ed, 2166, pos)

        def check_centered(saved, name, edge=None):
            wait(lambda: sel()[:2] == saved[:2])
            time.sleep(.16)
            height = message(ed, 2279)
            y = ct.c_ssize_t(message(ed, 2165, 0, saved[1])).value
            page = message(ed, 2370)
            current = sel()
            print(name, "selection / first", current, "row", y // height, "page", page, flush=True)
            assert current[:2] == saved[:2] and 0 <= y < page * height
            if edge == "first":
                assert current[2] == 0
            elif edge == "last":
                assert y // height == page - 1
            else:
                assert y // height == page // 2, (saved, current, y, height, page)
            assert message(ed, 2189) >= 2 and message(ed, 2095) and message(ed, 2773)
            assert message(ed, 2097) != message(ed, 2482, 0)
            # PrintWindow cannot reliably read DirectWrite surfaces on the
            # private desktop. The separate secondary-screen test reads pixels.

        def alt(vk):
            assert u.PostMessageW(ed, 0x104, vk, (1<<29)|1)

        def wait(fn):
            return wait_until(fn, child, 4)

        def enter(q):
            assert u.PostMessageW(q, 0x100, 13, 1)

        def dialog():
            command(host, 840)
            h = wait(handle)
            wait(lambda: u.IsWindowVisible(h))
            check_display(h, work)
            return h, item(h, 10), item(h, 11)

        def snap(h, key):
            time.sleep(.09)
            check_display(h, work)
            assert capture(h, out/(key+".png"))

        def choose(value, expected=None, key=None, second=False):
            h, q, lb = dialog()
            set_text(q, value)
            if expected is not None:
                wait(lambda: message(lb, 395) == expected)
            else:
                wait(lambda: message(lb, 395) > 0)
            if second:
                message(q, 0x100, 0x28, 1)
                assert message(lb, 392) == 1
            if key:
                snap(h, key)
            enter(q)
            wait(lambda: not u.IsWindow(h))
            time.sleep(.12)
        time.sleep(.25)
        print("windows", theme, mode, box(pv), box(host), flush=True)
        # Exercise the real accelerator path on this private message queue.
        tid = k.GetCurrentThreadId()
        assert u.AttachThreadInput(tid, child.tid, True)
        original = (ct.c_ubyte*256)()
        assert u.GetKeyboardState(original)
        try:
            state = (ct.c_ubyte*256).from_buffer_copy(original)
            state[0x11] = 0x80
            assert u.SetKeyboardState(state)
            assert u.PostMessageW(ed, 0x100, 0x50, 1)
            h = wait(handle)
            wait(lambda: u.IsWindowVisible(h))
            check_display(h, work)
        finally:
            u.SetKeyboardState(original)
            u.AttachThreadInput(tid, child.tid, False)
        q, lb = item(h, 10), item(h, 11)
        wait(lambda: message(lb, 395) == 4)
        snap(h, "empty")
        enter(q)
        wait(lambda: message(lb, 395) == 3)
        set_text(q, "@设备")
        message(item(h, 23), 0xf5)
        assert label(q) == ">设备", label(q)
        message(item(h, 22), 0xf5)
        assert label(q) == ":"
        message(item(h, 20), 0xf5)
        assert label(q) == ""
        for value in [":0", ":99888888", ":-2", ":12345678912345678912345678912345678", ":2x", "@无此标题", ">无此命令"]:
            set_text(q, value)
            assert message(lb, 395) == 0, value
        command(h, 2)
        wait(lambda: not u.IsWindow(h))
        assert sel() == (0, 0, 0), sel()
        raw = text.encode()
        expected=raw.rindex("## 设备清单".encode())
        assert loc(expected) == 146
        choose("＠设备", 2, "chapters", True)
        print("heading", sel(), expected, flush=True)
        wait(lambda: sel()[1] == expected)
        assert sel()[0] == expected and sel()[2]>100
        prev = sel()
        choose(":31", 1, "line")
        assert loc(sel()[1]) == 30
        later = sel()
        alt(0x25)
        check_centered(prev, "back-heading")
        alt(0x27)
        check_centered(later, "forward-line")
        alt(0x25)
        check_centered(prev, "back-again")
        choose("：1", 1)
        command(host, 848)
        time.sleep(.1)
        assert sel() == (0, 0, 0), sel()
        last = message(ed, 2154)
        choose(":" + str(last), 1)
        end = sel()
        alt(0x25)
        check_centered((0, 0), "first", "first")
        alt(0x27)
        check_centered(end, "last", "last")
        caret = raw.index(paragraph.encode()) + 31 * len(paragraph.encode())
        message(ed, 2160, caret+6, caret)
        wrapped = sel()
        assert message(ed, 2235, loc(caret)) > 5
        choose(":1", 1)
        place(host, work, 815, 613)
        time.sleep(.22)
        alt(0x25)
        check_centered(wrapped, "wrapped-resized")
        alt(0x27)
        check_centered((0, 0), "after-resize", "first")
        place(host, work, 1160, 720)
        time.sleep(.2)
        print("PASS single document, duplicates, undo/redo jumps, branch", flush=True)
        if mode == "editor":
            choose(">分栏", 1, "commands")
            wait(lambda: u.IsWindowVisible(pv))
            wait(lambda: event(log, 'preview_first_draw'))
            print("PASS pure editor chapters and view command", flush=True)
            return
        choose(">仅编辑", 1, "commands")
        wait(lambda: not u.IsWindowVisible(pv))
        choose(">分栏", 1)
        wait(lambda: u.IsWindowVisible(pv))
        time.sleep(.35)
        print("pane", box(pv), box(host), flush=True)

        def point(x, y):
            return x+(y<<16)

        def click(x, y):
            message(pv, 0x201, 1, point(x, y))
            message(pv, 0x202, 0, point(x, y))

        def alt_click(x, y):
            # Only attach the harness to the isolated queue it created. This
            # changes no physical keyboard state and never sends global input.
            tid = k.GetCurrentThreadId()
            assert u.AttachThreadInput(tid, child.tid, True)
            keys = (ct.c_ubyte*256)()
            assert u.GetKeyboardState(keys)
            try:
                state = (ct.c_ubyte*256).from_buffer_copy(keys)
                state[0x12] = 0x80
                assert u.SetKeyboardState(state)
                click(x, y)
            finally:
                u.SetKeyboardState(keys)
                u.AttachThreadInput(tid, child.tid, False)
        alt_click(186, 125)
        time.sleep(.16)
        print('source', sel(), event(log, 'preview_source_jump'), flush=True)
        assert sel()[1] == raw.index("重要文字".encode()), sel()
        assert sel()[0] == sel()[1] and message(ed, 2159) == 0
        command(host, 847)
        wait(lambda: sel() == (0, 0, 0))
        left, top, _, _=box(pv)
        assert u.PostMessageW(pv, 0x7b, pv, point(left+304, top+125))
        popup=wait(lambda: matching_window(child.pid,"#32768"))
        check_display(popup, work)
        time.sleep(.09)
        print("context", box(popup), capture(popup, out/'menu.png'), flush=True)
        for key in (0x28, 13):
            assert u.PostMessageW(host, 0x100, key, 1)
            time.sleep(.08)
        wait(lambda: not matching_window(child.pid,"#32768"))
        print("context jump", sel(), flush=True)
        assert sel()[1] == raw.rindex("重要文字".encode())
        command(host, 847)
        wait(lambda: sel() == (0, 0, 0))
        alt_click(38, 159)
        time.sleep(.14)
        assert message(ed, 2159) == 0
        print("task", sel(), flush=True)
        assert loc(sel()[1]) == 4
        click(38, 159)
        wait(lambda: message(ed, 2159) != 0)
        message(ed, 2176)
        wait(lambda: message(ed, 2159) == 0)
        time.sleep(.3)
        print("PASS Alt+click source and normal task toggling", flush=True)
        click(62, 195)
        wait(lambda: event(log, 'preview_fragment_navigate'))
        assert sel()[1]==raw.index("## 设备清单".encode()),sel()
        command(host, 847)
        wait(lambda: loc(sel()[1]) == 4)
        print("PASS fragment and back", flush=True)
        # At a single-pane width Alt+click must expose the editor. Back must
        # restore the preview, including when split was narrowed to a tab.
        choose(":1", 1)
        for width, mode_id in [(1160, 123), (625, 125)]:
            command(host, 121)
            place(host, work, width, 664)
            time.sleep(.17)
            command(host, mode_id)
            wait(lambda: u.IsWindowVisible(pv) and not u.IsWindowVisible(ed))
            time.sleep(.28)
            x = int(min(50, max(34, (box(pv)[2]-box(pv)[0])*.075)))+12
            if width > 1050:
                x = 160
            alt_click(x, 125)
            wait(lambda: u.IsWindowVisible(ed))
            assert loc(sel()[1]) == 2, sel()
            alt(0x25)
            wait(lambda: u.IsWindowVisible(pv) and not u.IsWindowVisible(ed))
            alt(0x27)
            wait(lambda: u.IsWindowVisible(ed))
            assert loc(sel()[1]) == 2
        place(host, work, 1160, 720)
        command(host, 121)
        time.sleep(.2)
        print("PASS preview only, narrow split, back and forward", flush=True)
        root = out/'工作区'
        root.mkdir()
        other = root/'快速打开.md'
        content="# 子文件\r\n\r\n目标章节\r\n"
        other.write_bytes(content.encode())
        drop(host, root)
        time.sleep(.5)
        message(ed, 2160, caret+6, caret)
        message(ed, 2613, 28)
        time.sleep(.12)
        here = sel()
        choose("快开", 1, "files")
        wait(lambda: message(ed, 2006) == len(content.encode()))
        message(ed, 0x102, ord("中"))
        wait(lambda: message(ed, 2159) != 0)
        command(host, 847)
        warning = wait(handle)
        check_display(warning, work)
        command(warning, 2)
        wait(lambda: not handle())
        assert message(ed, 2006) == len(content.encode())+3
        message(ed, 2176)
        wait(lambda: message(ed, 2159) == 0)
        command(host, 847)
        wait(lambda: message(ed, 2006) == len(raw))
        time.sleep(.32)
        print("restore", here, sel(), flush=True)
        check_centered(here, "cross-file")
        alt(0x27)
        wait(lambda: message(ed, 2006) == len(content.encode()))
        command(host, 847)
        wait(lambda: message(ed, 2006) == len(raw))
        check_centered(here, "cross-file-again")
        # Missing targets must not consume the forward item or modify the open file.
        missing = root/'临时改名.md'
        other.rename(missing)
        try:
            count = len([e for e in records(log) if e['stage'] == 'open_requested'])
            command(host, 848)
            wait(lambda: len([e for e in records(log) if e['stage'] == 'open_requested'])>count)
            time.sleep(.45)
            if handle():
                command(handle(), 1)
            assert message(ed, 2006) == len(raw)
        finally:
            missing.rename(other)
        command(host, 848)
        wait(lambda: message(ed, 2006) == len(content.encode()))
        command(host, 847)
        wait(lambda: message(ed, 2006) == len(raw))
        assert other.read_bytes() == content.encode()
        assert not message(ed, 2159)
        print("PASS workspace, cross-file selection, dirty cancel, forward and back", flush=True)

def large_outline(exe, work, out):
    source = "".join(f"## 测试章节 {i:04d}\r\n\r\n记录。\r\n\r\n" for i in range(5000))
    with session(exe, out, source, work, "light", "editor") as (child, host, ed, _, log):
        command(host, 840)
        h = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        wait_until(lambda: u.IsWindowVisible(h), child)
        check_display(h, work)
        q, lb = u.GetDlgItem(h, 10), u.GetDlgItem(h, 11)
        samples = []
        for value in ["@", "@测章", "@章4", "@章49", "@章499", "@章4999"]:
            start = time.perf_counter()
            set_text(q, value)
            count = message(lb, 395)
            samples.append(dict(count=count, ms=round((time.perf_counter()-start)*1000, 3)))
        assert samples[0]["count"] == 100 and samples[-1]["count"] == 1
        assert u.PostMessageW(q, 0x100, 13, 1)
        wait_until(lambda: message(ed, 2008) == source.encode().rindex(b"## "), child)
        assert not event(log, "markdown_parsed")
        assert not message(ed, 2159)
        (out / "queries.json").write_text(json.dumps(samples), encoding="utf8")
        print("PASS 5,000 headings without preview layout", samples, flush=True)


if __name__ == '__main__':
    # The harness and its child share a private desktop for real modal dialogs.
    # No SwitchDesktop, SendInput, clipboard writes or pointer movement.
    desk = u.CreateDesktopW(name, None, None, 0, 0x00ff, None)
    if not desk or not u.SetThreadDesktop(desk):
        raise ct.WinError(ct.get_last_error())
    work = secondary_display()
    print("isolated secondary", work, flush=True)
    exe, out = map(lambda s: Path(s).resolve(), sys.argv[1:3])
    exercise(exe, work, 'rose', 'split', out/'split')
    exercise(exe, work, 'dark', 'editor', out/'editor')
    large_outline(exe, work, out/'large')
