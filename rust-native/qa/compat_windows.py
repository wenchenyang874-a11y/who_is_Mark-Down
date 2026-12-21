"""Two independent native processes sharing an isolated settings directory."""
import json
from pathlib import Path
import sys
import time

from round2 import command, event, message, spawn
from round8_appearance import item
from round9_appearance import text
from round10_workspace import close
from smoke import USER32, matching_window, wait_until


def bind(child, host, row, vk):
    command(host, 824)
    dlg = wait_until(lambda: matching_window(child.pid, "#32770"), child)
    wait_until(lambda: USER32.IsWindowVisible(dlg), child)
    message(item(dlg, 10), 0x186, row)
    command(dlg, 10 | (1 << 16))
    entry = item(dlg, 12)
    USER32.PostMessageW(entry, 256, vk, 1)
    wait_until(lambda: text(entry) == f"F{vk-111}", child)
    command(dlg, 1)
    wait_until(lambda: not USER32.IsWindow(dlg), child)


def run(exe, out):
    out.mkdir(parents=True)
    windows = []
    settings = out / "state" / "window.json"

    def bindings():
        return json.loads(settings.read_bytes()).get("bindings", {}) if settings.exists() else {}

    try:
        for n in range(2):
            doc = out / f"sample-{n}.md"
            doc.write_bytes(("# 中文笔记\r\n\r\n" + "中文长文档 **加粗** English 1234567890\r\n\r\n" * (50000 if n else 10)).encode())
            child, host, editor, preview, log = spawn(exe, out, doc, label=f"window-{n}")
            windows.append((child, host))
            wait_until(lambda: event(log, "preview_first_draw"), child, 40)
            wait_until(lambda: event(log, "input_message_loop_ready"), child)
            print(doc.stat().st_size, event(log, "preview_first_draw")["elapsed_ms"], flush=True)
        bind(*windows[0], 3, 113)
        wait_until(lambda: bindings().get("103") == 113, child)
        bind(*windows[1], 2, 113)
        wait_until(lambda: event(log, "operation_failed",
                                lambda r: r["details"]["phase"] == "shortcut_conflict"), child)
        assert bindings() == {"103": 113}
        bind(*windows[1], 2, 115)
        wait_until(lambda: bindings().get("102") == 115, child)
        print("bindings", bindings(), flush=True)
        # Target the synthetic editor only. WM_CHAR tests committed text, not an IME candidate UI.
        original = doc.read_bytes()
        message(editor, 2025, 0)
        start = time.perf_counter()
        for ch in "输入汉字":
            USER32.PostMessageW(editor, 258, ord(ch), 1)
        wait_until(lambda: message(editor, 2006) == len(original)+12, child)
        print("committed text ms", round((time.perf_counter()-start)*1000, 1), flush=True)
        command(host, 103)
        wait_until(lambda: event(log, "save_completed"), child)
        assert doc.read_bytes() == "输入汉字".encode() + original
    finally:
        for child, host in reversed(windows):
            close(child, host, out)
    assert bindings() == {"103": 113, "102": 115}, bindings()
    print("PASS two windows, large document, Chinese text and independent shortcuts")


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:]))
