"""Check file-specific preview styles across files and fresh processes."""
from pathlib import Path
import json
import sys
import time
from round2 import event, message, spawn
from round8_appearance import item
from smoke import USER32, matching_window, wait_until


def run(exe, out, doc, label, expected, change=None, cancel=False):
    child, host, editor, _, log = spawn(exe, out, doc, label)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        assert USER32.MoveWindow(host, 20, 20, 1300, 720, True)
        message(item(host, 316), 245)
        popup = wait_until(lambda: matching_window(child.pid, "WimdFormatPicker"), child)
        assert message(item(popup, 10 + expected[0]), 240) == 1
        if doc:
            assert message(item(popup, 20 + expected[1]), 240) == 1
        else:
            assert not USER32.GetDlgItem(popup, 20)
        if change:
            message(item(popup, 10 + change[0]), 245)
            message(item(popup, 20 + change[1]), 245)
        path = out / "state" / "window.json"
        # Poll metadata, not the old file. A Python read handle can briefly
        # deny Windows the delete sharing needed for the pending atomic swap.
        def version():
            try:
                stat = path.stat()
                return stat.st_ino, stat.st_mtime_ns, stat.st_size
            except FileNotFoundError:
                return None

        before = version()
        message(item(popup, 2 if cancel else 1), 245)
        wait_until(lambda: not USER32.IsWindow(popup), child)
        assert not message(editor, 2159)
        if change and not cancel:
            def persisted():
                current = version()
                if current is None or current == before:
                    return False
                settings = json.loads(path.read_text(encoding="utf8"))
                styles = settings.get("file_styles", {})
                return (settings["number_style"] == change[0]
                        and list(styles.values()) == ([] if change[1] == 4 else [change[1]]))
            wait_until(persisted, child)
        print(label, "passed", flush=True)
    finally:
        if popup := matching_window(child.pid, "WimdFormatPicker"):
            USER32.PostMessageW(popup, 16, 0, 0)
            time.sleep(.1)
        USER32.PostMessageW(host, 16, 0, 0)
        assert child.wait(5) == 0


def main(exe, out):
    out.mkdir(parents=True, exist_ok=False)
    a, b = out / "文件甲.md", out / "文件乙.md"
    original = "99. 甲\n100. 乙\n    1. 子项\n".encode()
    for path in (a, b):
        path.write_bytes(original)
    run(exe, out, a, "set", (0, 4), (1, 3))
    run(exe, out, b, "other", (1, 4), (2, 0), True)
    run(exe, out, a, "reopen", (1, 3), (2, 4))
    run(exe, out, a, "inherit", (2, 4))
    run(exe, out, None, "untitled", (2, 4))
    assert a.read_bytes() == b.read_bytes() == original


if __name__ == "__main__":
    main(*[Path(p).resolve() for p in sys.argv[1:]])
