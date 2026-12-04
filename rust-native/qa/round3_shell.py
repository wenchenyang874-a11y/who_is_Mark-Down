"""Validate the app menu, system folder picker and separately owned child window."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from round2 import KERNEL, command, event, message, spawn, terminal
from round2_dialogs import file_dialog
from round3 import TV_COUNT
from smoke import USER32, matching_window, records, wait_until


class ProcessEntry(ct.Structure):
    _fields_ = [
        ("size", w.DWORD), ("usage", w.DWORD), ("pid", w.DWORD),
        ("heap", ct.c_size_t), ("module", w.DWORD), ("threads", w.DWORD),
        ("parent", w.DWORD), ("priority", w.LONG), ("flags", w.DWORD),
        ("exe", w.WCHAR * 260),
    ]


KERNEL.CreateToolhelp32Snapshot.argtypes = (w.DWORD, w.DWORD)
KERNEL.CreateToolhelp32Snapshot.restype = w.HANDLE
KERNEL.Process32FirstW.argtypes = (w.HANDLE, ct.POINTER(ProcessEntry))
KERNEL.Process32NextW.argtypes = (w.HANDLE, ct.POINTER(ProcessEntry))
USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND


def children(parent):
    snapshot = KERNEL.CreateToolhelp32Snapshot(2, 0)
    if snapshot in (None, ct.c_void_p(-1).value):
        raise OSError(ct.get_last_error(), "Could not read process list")
    result = []
    try:
        item = ProcessEntry()
        item.size = ct.sizeof(item)
        if not KERNEL.Process32FirstW(snapshot, ct.byref(item)):
            return result
        while True:
            if item.parent == parent and item.exe.lower() == "wimd-native-probe.exe":
                result.append(item.pid)
            if not KERNEL.Process32NextW(snapshot, ct.byref(item)):
                return result
    finally:
        KERNEL.CloseHandle(snapshot)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    folder = out / "菜单打开的工作区"
    folder.mkdir()
    fixture = folder / "章节.md"
    doc = "# 文件夹\n\n" + "原始段落。\n\n" * 85
    fixture.write_bytes(doc.encode())
    child, host, editor, _, log = spawn(args.exe.resolve(), out, fixture)
    evidence = {}
    secondary_window = None
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        command(host, 107)
        file_dialog(child, folder, folder=True)
        tree = USER32.GetDlgItem(host, 154)
        wait_until(lambda: USER32.IsWindowVisible(tree) and message(tree, TV_COUNT) == 2, child)
        evidence["native_folder_picker_opens_workspace"] = True

        command(host, 106)
        other_pid = wait_until(lambda: next(iter(children(child.pid)), None), child, 8)
        secondary_window = wait_until(lambda: matching_window(other_pid, "WimdNativeProbe"), child, 8)
        assert secondary_window != host and message(editor, 2006) == len(doc.encode())
        assert USER32.PostMessageW(secondary_window, 0x0010, 0, 0)
        wait_until(lambda: not matching_window(other_pid, "WimdNativeProbe"), child)
        secondary_window = None
        evidence["independent_new_window"] = True

        message(editor, 2613, 34)
        assert message(editor, 2152) == 34
        after = doc.replace("原始段落。", "后续段落。", 1)
        fixture.write_bytes(after.encode())
        assert USER32.PostMessageW(host, 0x0006, 1, 0)
        wait_until(lambda: event(log, "external_change_detected"), child)
        command(host, 108)
        wait_until(lambda: sum(row["stage"] == "editor_document_applied" for row in records(log)) >= 2, child)
        assert message(editor, 2152) == 34
        evidence["external_change_notification_and_reload_keeps_position"] = True
    finally:
        if secondary_window:
            USER32.PostMessageW(secondary_window, 0x0010, 0, 0)
        if (dialog := matching_window(child.pid, "#32770")):
            command(dialog, 2)
            wait_until(lambda: not matching_window(child.pid, "#32770"), child)
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
