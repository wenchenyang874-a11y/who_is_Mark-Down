"""Window-level editing, reading and preference tests in a disposable profile."""
import json
from pathlib import Path
import sys
import time

from round2 import command, event, message, spawn
from round6_editing import focus_of, selected, set_text, text
from round10_workspace import close
from round12_navigation import shot
from smoke import USER32, wait_until


def main(exe, out):
    out.mkdir()
    path = out / "阅读测试.md"
    head = "中文 Rust 42!🙂"
    source = head + "\n\n甲12 乙34\n\n" + "".join(f"段落 {i:03}\n\n" for i in range(250))
    path.write_bytes(source.encode())
    profile = out / "state" / "window.json"
    children = []

    def start(name):
        child, host, editor, preview, log = spawn(exe, out, path, name)
        children.append(child)
        wait_until(lambda: event(log, "preview_first_draw"), child)
        wait_until(lambda: message(editor, 2006) == len(source.encode()), child)
        return child, host, editor, preview

    try:
        child, host, editor, preview = start("first")
        control = lambda number: USER32.GetDlgItem(host, number)
        message(editor, 2160, 0, len(head.encode()))
        wait_until(lambda: "4 字" in text(control(831)) and "12 字符" in text(control(831)), child)
        shot(host, out / "selection.png")
        command(host, 123)
        wait_until(lambda: not USER32.IsWindowVisible(editor) and "字符" not in text(control(831)), child)
        command(host, 121)
        wait_until(lambda: USER32.IsWindowVisible(editor) and "12 字符" in text(control(831)), child)
        message(editor, 2160, 7, 8)
        wait_until(lambda: "1 字符" in text(control(831)), child)
        message(editor, 2160, 0, 0)
        wait_until(lambda: "字符" not in text(control(831)), child)
        print("PASS selection counts and deselection", flush=True)

        # Drag across the first rendered line independently of the editor.
        def drag_preview():
            for y in range(36, 73, 6):
                message(preview, 0x201, 1, (y << 16) | 51)
                message(preview, 0x200, 1, (y << 16) | 178)
                message(preview, 0x202, 0, (y << 16) | 178)
                time.sleep(.16)
                if "字符" in text(control(831)):
                    return True
            return False

        assert drag_preview()
        shot(host, out / "preview-selection.png")
        message(preview, 0x201, 1, 0)
        message(preview, 0x202, 0, 0)
        wait_until(lambda: "字符" not in text(control(831)), child)
        print("PASS preview selection", flush=True)
        command(host, 171)
        query = wait_until(lambda: control(180), child)
        value = wait_until(lambda: control(181), child)
        wait_until(lambda: focus_of(host) == query, child)

        def click(number):
            message(control(number), 0xF5)

        def key(field, code):
            assert USER32.PostMessageW(field, 0x100, code, 1)
            assert USER32.PostMessageW(field, 0x101, code, 1)

        for term in ("Rust", "甲12"):
            set_text(query, term)
            wait_until(lambda: text(control(188)) == "1/1", child)
            click(183)
            time.sleep(.15)
        set_text(query, "未执行")
        for code, term in ((38, "甲12"), (38, "Rust"), (40, "甲12"), (40, "未执行")):
            key(query, code)
            wait_until(lambda: text(query) == term, child)
        print("PASS search history and draft", flush=True)
        click(208)
        set_text(query, r"(?P<word>[甲乙])(\d+)")
        wait_until(lambda: text(control(188)).endswith("/2"), child)
        replacement = "$2-${word}-$$"
        set_text(value, replacement)
        shot(host, out / "capture.png")
        click(207)
        expected = source.replace("甲12 乙34", "12-甲-$ 34-乙-$")
        wait_until(lambda: message(editor, 2006) == len(expected.encode()), child)
        assert bytes(message(editor, 2007, i) & 255 for i in range(48)) == expected.encode()[:48]
        message(editor, 2176)
        wait_until(lambda: message(editor, 2006) == len(source.encode()), child)
        set_text(value, "另一个")
        key(value, 38)
        wait_until(lambda: text(value) == replacement, child)
        set_text(value, "$99")
        click(207)
        wait_until(lambda: text(control(188)) == "捕获组有误", child)
        assert message(editor, 2006) == len(source.encode())
        click(205)
        print("PASS capture expansion, undo, replacement history and invalid reference", flush=True)

        caret = len(source[:source.index("段落 075")].encode())
        message(editor, 2160, caret - 2, caret)
        message(editor, 2613, 133)
        wait_until(lambda: message(editor, 2152) == 133, child)
        time.sleep(.25)
        top = message(editor, 2152)
        close(child, host, out)
        saved = json.loads(profile.read_text("utf8"))
        assert saved["startup_updates"] is False and saved["reading"][0][1:3] == [top, caret]
        assert replacement not in str(saved) and "未执行" not in str(saved)
        child, host, editor, preview = start("reopened")
        time.sleep(.4)
        print("RESTORE", top, caret, message(editor, 2152), selected(editor), flush=True)
        shot(host, out / "reopened.png")
        assert selected(editor) == (caret, caret) and message(editor, 2152) == top
        print("PASS reading line and caret, selection cleared", flush=True)
        for state in (True, False):
            command(host, 828)
            wait_until(lambda: json.loads(profile.read_text("utf8"))["startup_updates"] is state, child)
        close(child, host, out)
        child, host, editor, preview = start("preview")
        command(host, 123)
        wait_until(lambda: not USER32.IsWindowVisible(editor), child)
        message(preview, 0x20A, (-960 & 0xffff) << 16)
        wait_until(lambda: event(out / "preview.jsonl", "preview_scroll_mapped"), child)
        time.sleep(.3)
        close(child, host, out)
        saved_line = json.loads(profile.read_text("utf8"))["reading"][0][1]
        assert saved_line > top, saved_line
        child, host, editor, preview = start("restored-preview")
        wait_until(lambda: not USER32.IsWindowVisible(editor), child)
        time.sleep(.3)
        close(child, host, out)
        actual = json.loads(profile.read_text("utf8"))["reading"][0][1]
        print("RESTORED PREVIEW", saved_line, actual, flush=True)
        assert saved_line == actual
        assert path.read_bytes() == source.encode()
        print("PASS default off and both persisted toggles without contacting GitHub")
    finally:
        for child in children:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)


if __name__ == "__main__":
    main(*[Path(p).resolve() for p in sys.argv[1:]])
