"""Verify no-path editing, the native file dialogs and local log export."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from round2 import command, event, message, spawn, terminal
from smoke import USER32, WNDENUMPROC, matching_window, wait_until

USER32.EnumChildWindows.argtypes = (w.HWND, WNDENUMPROC, w.LPARAM)
USER32.GetDlgCtrlID.argtypes = (w.HWND,)


def file_dialog(child, path, folder=False):
    def find_ready_dialog():
        window = matching_window(child.pid, "#32770")
        if not window or not USER32.IsWindowVisible(window):
            return None
        controls = []

        @WNDENUMPROC
        def visit(handle, parameter):
            name = ct.create_unicode_buffer(64)
            USER32.GetClassNameW(handle, name, len(name))
            if name.value == "Edit" and USER32.IsWindowVisible(handle):
                controls.append((handle, USER32.GetDlgCtrlID(handle)))
            return True

        USER32.EnumChildWindows(window, visit, 0)
        fields = [handle for handle, control in controls if control in (1001, 1152)]
        if len(fields) == 1:
            return window, fields[0]
        if len(controls) == 1:
            return window, controls[0][0]
        return None

    window, field = wait_until(find_ready_dialog, child)
    text = ct.create_unicode_buffer(str(path))
    message(field, 0x000C, 0, ct.addressof(text))
    if folder:
        from capture_hwnd import capture
        button = USER32.GetDlgItem(window, 1)
        assert button, "Missing folder selection button"
        USER32.PostMessageW(button, 0x00F5, 0, 0)
        try:
            wait_until(lambda: not matching_window(child.pid, "#32770"), child, 3)
        except TimeoutError:
            capture(window, path.parent / "folder-picker.png")
            raise
        return
    command(window, 1)
    wait_until(lambda: not matching_window(child.pid, "#32770"), child)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    fixture = output / "打开此文档.md"
    fixture.write_text("# 打开测试\n\n第一行。", encoding="utf-8")
    child, host, editor, _, log = spawn(args.exe.resolve(), output)
    try:
        wait_until(lambda: event(log, "input_message_loop_ready"), child)
        message(editor, 0x0102, ord("初"), 1)
        command(host, 103)
        novel = output / "初始保存.md"
        file_dialog(child, novel)
        wait_until(lambda: event(log, "save_completed"), child)
        assert novel.read_text(encoding="utf-8") == "初"
        command(host, 102)
        file_dialog(child, fixture)
        wait_until(lambda: event(log, "editor_document_applied"), child)
        assert message(editor, 2006) == fixture.stat().st_size
        fresh = output / "另存副本.md"
        command(host, 104)
        file_dialog(child, fresh)
        wait_until(lambda: fresh.exists() and fresh.read_bytes() == fixture.read_bytes(), child)
        command(host, 101)
        wait_until(lambda: message(editor, 2006) == 0, child)
        export = output / "诊断副本.jsonl"
        command(host, 140)
        file_dialog(child, export)
        wait_until(export.exists, child)
        content = [json.loads(line) for line in export.read_text(encoding="utf-8").splitlines()]
        assert content[0]["stage"] == "entry"
        assert any(row["stage"] == "save_completed" for row in content)
        assert "打开此文档" not in export.read_text(encoding="utf-8")
        evidence = {"first_save": True, "open_dialog": True, "save_as": True, "new": True, "local_log_export": True}
        (output / "dialog-evidence.json").write_text(json.dumps(evidence), encoding="utf-8")
        print(json.dumps(evidence))
    finally:
        if (active := matching_window(child.pid, "#32770")):
            command(active, 2)
            wait_until(lambda: not matching_window(child.pid, "#32770"), child)
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, output) == 0


if __name__ == "__main__":
    main()
