"""Exercise the portable editor through its own Windows controls and files."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
import subprocess
import time

from PIL import Image

from capture_hwnd import capture
from smoke import USER32, matching_window, records, wait_until

KERNEL = ct.WinDLL("kernel32", use_last_error=True)
KERNEL.OpenThread.argtypes = (w.DWORD, w.BOOL, w.DWORD)
KERNEL.OpenThread.restype = w.HANDLE
KERNEL.SuspendThread.argtypes = (w.HANDLE,)
KERNEL.SuspendThread.restype = w.DWORD
KERNEL.ResumeThread.argtypes = (w.HANDLE,)
KERNEL.ResumeThread.restype = w.DWORD
KERNEL.CloseHandle.argtypes = (w.HANDLE,)
USER32.IsWindowVisible.argtypes = (w.HWND,)
USER32.GetWindowRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.MoveWindow.argtypes = (w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.BOOL)


def message(window, kind, argument=0, param=0):
    value = ct.c_size_t()
    if not USER32.SendMessageTimeoutW(window, kind, argument, param, 2, 2000, ct.byref(value)):
        raise OSError(ct.get_last_error(), f"message {kind:04x}")
    return value.value


def command(window, id):
    assert USER32.PostMessageW(window, 0x0111, id, 0)


def event(log, kind, predicate=lambda row: True):
    return next((row for row in reversed(records(log))
                 if row["stage"] == kind and predicate(row)), None)


def terminal(process, home):
    try:
        return process.wait(timeout=6)
    except subprocess.TimeoutExpired:
        if (handle := matching_window(process.pid, "#32770")):
            USER32.PostMessageW(handle, 0x0111, 7, 0)
        try:
            return process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=4)
            raise RuntimeError(f"Owned probe required termination: {home}")


def spawn(exe, directory, fixture=None, label="run", *, startupinfo=None):
    log = directory / f"{label}.jsonl"
    command_line = [str(exe), "--state-dir", str(directory / "state"), "--log", str(log)]
    if fixture:
        command_line.append(str(fixture))
    child = subprocess.Popen(command_line, startupinfo=startupinfo)
    main = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
    try:
        editor = wait_until(lambda: USER32.FindWindowExW(main, None, "Scintilla", None), child)
        preview = wait_until(lambda: USER32.FindWindowExW(main, None, "WimdNativeProbePreview", None), child)
    except Exception:
        USER32.PostMessageW(main, 0x0010, 0, 0)
        terminal(child, directory)
        raise
    return child, main, editor, preview, log


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    image = Image.new("RGBA", (180, 80), (26, 160, 115, 255))
    image.save(output / "图示.png")
    small = output / "短文档.md"
    large = output / "大文档.md"
    content = "# 文档测试\r\n\r\n| 状态 | 数量 |\r\n|---|---:|\r\n|测试|2|\r\n\r\n![图示](图示.png)\r\n"
    for target, text in [(small, content), (large, content + "".join(
            f"\r\n## 长文档章节 {index}\r\n\r\n用于原生滚动的合成段落。\r\n" for index in range(1200)))]:
        target.write_bytes(b"\xef\xbb\xbf" + text.encode())
    exe = args.exe.resolve()
    evidence = {}
    child, host, editor, preview, log = spawn(exe, output, large)
    try:
        wait_until(lambda: event(log, "preview_first_draw", lambda row: row["details"]["blocks_drawn"] > 0), child)
        wait_until(lambda: event(log, "local_images_completed", lambda row: row["details"]["decoded"] == 1), child)
        assert capture(host, output / "preview.png")
        evidence["table_image_capture"] = True
        word = (120 & 0xffff) << 16
        message(preview, 0x020A, ((-720) & 0xffff) << 16)
        wait_until(lambda: event(log, "preview_scroll_mapped"), child)
        assert message(editor, 2152) > 0
        # A genuine editor wheel message crosses the same SCN_UPDATEUI path
        # used by the mouse. The final preview position must not echo back.
        message(editor, 0x020A, word)
        wait_until(lambda: event(log, "editor_scroll_mapped"), child)
        before = message(editor, 2152)
        time.sleep(0.20)
        assert before == message(editor, 2152)
        evidence["bidirectional_scroll"] = True
        for command_id, expected in [(120, (True, False)), (120, (False, True)), (120, (True, True))]:
            command(host, command_id)
            wait_until(lambda: (bool(USER32.IsWindowVisible(editor)), bool(USER32.IsWindowVisible(preview))) == expected, child)
        split = USER32.FindWindowExW(host, None, "WimdNativeSplitter", None)
        assert split
        message(split, 0x0100, 0x27)
        command(host, 122)
        wait_until(lambda: not USER32.IsWindowVisible(preview), child)
        evidence["three_modes"] = True
        # Test the watchdog on the exact UI thread owned by this test child.
        pid = w.DWORD()
        ui_thread = USER32.GetWindowThreadProcessId(host, ct.byref(pid))
        assert pid.value == child.pid
        thread = KERNEL.OpenThread(0x0002, False, ui_thread)
        if not thread:
            raise OSError(ct.get_last_error(), "Unable to open owned probe UI thread")
        try:
            assert KERNEL.SuspendThread(thread) != 0xffffffff
            try:
                wait_until(lambda: event(log, "ui_heartbeat_pending"), child, 5)
                evidence["heartbeat_on_disk_before_resume"] = True
            finally:
                KERNEL.ResumeThread(thread)
        finally:
            KERNEL.CloseHandle(thread)
        wait_until(lambda: event(log, "ui_heartbeat_recovered"), child)
        end = message(editor, 2006)
        message(editor, 2025, end)
        message(editor, 0x0102, ord("中"), 1)
        command(host, 103)
        wait_until(lambda: event(log, "save_completed"), child)
        assert large.read_bytes().endswith("中".encode())
        assert large.read_bytes().startswith(b"\xef\xbb\xbf")
        assert large.read_bytes().count(b"\n") == large.read_bytes().count(b"\r\n")
        evidence["save_preserved_bom_and_crlf"] = True
        external = b"external change"
        large.write_bytes(external)
        message(editor, 0x0102, ord("文"), 1)
        command(host, 103)
        wait_until(lambda: event(log, "operation_failed", lambda row: row["details"]["phase"] == "conflict"), child)
        assert large.read_bytes() == external
        assert message(editor, 2159) != 0
        evidence["external_change_conflict"] = True
        assert USER32.PostMessageW(host, 0x0010, 0, 0)
        box = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        command(box, 2)
        wait_until(lambda: not matching_window(child.pid, "#32770"), child)
        assert matching_window(child.pid, "WimdNativeProbe")
        evidence["cancel_retains_dirty_document"] = True
    finally:
        if child.poll() is None:
            USER32.PostMessageW(host, 0x0010, 0, 0)
            end = time.perf_counter() + 2
            while time.perf_counter() < end and child.poll() is None:
                if dialog := matching_window(child.pid, "#32770"):
                    command(dialog, 7)
                    break
                time.sleep(0.025)
        assert terminal(child, output) == 0

    state = json.loads((output / "state" / "window.json").read_text())
    assert state["mode"] == "editor" and state["ratio"] == 525, state
    child, host, editor, preview, log = spawn(exe, output, small, label="restore")
    try:
        wait_until(lambda: USER32.IsWindowVisible(editor) and not USER32.IsWindowVisible(preview), child)
        evidence["view_and_split_ratio_persisted"] = True
        USER32.MoveWindow(host, 45, 45, 560, 580, True)
        command(host, 121)
        wait_until(lambda: USER32.IsWindowVisible(editor) and not USER32.IsWindowVisible(preview), child)
        command(host, 125)
        wait_until(lambda: not USER32.IsWindowVisible(editor) and USER32.IsWindowVisible(preview), child)
        evidence["narrow_view_switch"] = True
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, output) == 0
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
