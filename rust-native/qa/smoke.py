"""Launch only the isolated probe and target its own Windows handles."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
from ctypes import wintypes as w

from capture_hwnd import capture as capture_known_window

USER32 = ctypes.WinDLL("user32", use_last_error=True)
WNDENUMPROC = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
USER32.EnumWindows.argtypes = (WNDENUMPROC, w.LPARAM)
USER32.GetWindowThreadProcessId.argtypes = (w.HWND, ctypes.POINTER(w.DWORD))
USER32.GetClassNameW.argtypes = (w.HWND, w.LPWSTR, ctypes.c_int)
USER32.FindWindowExW.argtypes = (w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR)
USER32.FindWindowExW.restype = w.HWND
USER32.SendMessageTimeoutW.argtypes = (
    w.HWND, w.UINT, w.WPARAM, w.LPARAM, w.UINT, w.UINT, ctypes.POINTER(ctypes.c_size_t)
)
USER32.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
USER32.GetForegroundWindow.restype = w.HWND
USER32.GetWindowRect.argtypes = (w.HWND, ctypes.POINTER(w.RECT))


def wait_until(action, child, deadline=12):
    stop = time.perf_counter() + deadline
    while time.perf_counter() < stop:
        if child.poll() is not None:
            raise RuntimeError(f"Probe exited with code {child.returncode}")
        result = action()
        if result:
            return result
        time.sleep(0.008)
    raise TimeoutError("Timed out waiting for the isolated probe")


def records(path):
    if not path.exists():
        return []
    # A polling reader can see the incomplete line currently being flushed.
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1] if line]


def matching_window(process_id, expected_class=None):
    found = []

    @WNDENUMPROC
    def collect(handle, _):
        pid = w.DWORD()
        USER32.GetWindowThreadProcessId(handle, ctypes.byref(pid))
        if pid.value == process_id:
            name = ctypes.create_unicode_buffer(256)
            USER32.GetClassNameW(handle, name, len(name))
            if expected_class is None or name.value == expected_class:
                found.append(handle)
                return False
        return True

    USER32.EnumWindows(collect, 0)
    return found[0] if found else None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    work = args.output.resolve()
    work.mkdir(parents=True, exist_ok=False)
    log = work / "native.jsonl"
    fixture = args.fixture.resolve()
    original = hashlib.sha256(fixture.read_bytes()).hexdigest()
    child = subprocess.Popen([os.fspath(args.exe.resolve()), os.fspath(fixture), "--log", os.fspath(log)])
    window = None

    def draw_after(revision):
        return next((row for row in reversed(records(log)) if row["stage"] == "preview_first_draw"
                     and row["details"]["revision"] >= revision), None)

    try:
        window = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
        editor = wait_until(lambda: USER32.FindWindowExW(window, None, "Scintilla", None), child)
        first = wait_until(lambda: draw_after(1), child)
        screenshot_before = capture_known_window(window, work / "before-edit.png")
        previous = next(row["details"]["bytes"] for row in records(log)
                        if row["stage"] == "preview_requested" and row["details"]["revision"] == 1)
        result = ctypes.c_size_t()
        if not USER32.SendMessageTimeoutW(editor, 0x0102, ord("中"), 1, 2, 2000, ctypes.byref(result)):
            raise OSError(ctypes.get_last_error(), "Could not deliver WM_CHAR to the Scintilla child")
        after = wait_until(lambda: draw_after(2), child)
        matched = [entry for entry in records(log)
                   if entry["stage"] == "preview_requested" and entry["details"]["revision"] == after["details"]["revision"]]
        assert matched and matched[-1]["details"]["bytes"] == previous + len("中".encode())
        screenshot_after = capture_known_window(window, work / "after-edit.png")
        assert hashlib.sha256(fixture.read_bytes()).hexdigest() == original
        evidence = {
            "input": "WM_CHAR Unicode delivery to the owned Scintilla child",
            "first_draw": first,
            "after_unicode_edit": after,
            "fixture_sha256": original,
            "before_screenshot": screenshot_before,
            "after_screenshot": screenshot_after,
        }
        (work / "smoke.json").write_text(json.dumps(evidence, ensure_ascii=False, indent=2), encoding="utf-8")
        print(json.dumps(evidence, ensure_ascii=True))
    finally:
        if window:
            USER32.PostMessageW(window, 0x0010, 0, 0)
        try:
            child.wait(timeout=6)
        except subprocess.TimeoutExpired:
            # The child handle is the exact process this smoke run created.
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
