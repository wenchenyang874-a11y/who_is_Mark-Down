"""Probe native scroll and Windows input only against the owned synthetic window."""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

from capture_hwnd import capture
from smoke import USER32, matching_window, records, wait_until

USER32.SetForegroundWindow.argtypes = (wintypes.HWND,)
USER32.GetKeyboardLayout.argtypes = (wintypes.DWORD,)
USER32.GetKeyboardLayout.restype = wintypes.HANDLE
USER32.keybd_event.argtypes = (wintypes.BYTE, wintypes.BYTE, wintypes.DWORD, ctypes.c_size_t)


def main():
    parser = argparse.ArgumentParser()
    for name in ("exe", "fixture", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    log = output / "native.jsonl"
    child = subprocess.Popen(list(map(os.fspath, [
        args.exe.resolve(), args.fixture.resolve(), "--log", log, "--state-dir", output / "state",
    ])))
    handle = None
    evidence = {}
    try:
        handle = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
        wait_until(lambda: any(row["stage"] == "preview_first_draw" for row in records(log)), child)
        preview = USER32.FindWindowExW(handle, None, "WimdNativeProbePreview", None)
        if not preview:
            raise RuntimeError("Preview child handle is unavailable")
        assert capture(handle, output / "scroll-before.png")
        packed_delta = ((-720) & 0xFFFF) << 16
        result = ctypes.c_size_t()
        if not USER32.SendMessageTimeoutW(preview, 0x020A, packed_delta, 0, 2, 2000, ctypes.byref(result)):
            raise OSError(ctypes.get_last_error(), "Could not deliver wheel event to preview")
        time.sleep(0.15)
        assert capture(handle, output / "scroll-after.png")
        files = [output / "scroll-before.png", output / "scroll-after.png"]
        clips = []
        from PIL import Image
        for file in files:
            with Image.open(file) as image:
                width, height = image.size
                clip = image.crop((width // 2 + 32, 110, width - 40, height - 50))
                clips.append(hashlib.sha256(clip.tobytes()).hexdigest())
        evidence["preview_scroll_changed_captured_pixels"] = clips[0] != clips[1]
        assert evidence["preview_scroll_changed_captured_pixels"]

        # A blocked foreground transition is a coverage gap. Never send global
        # keyboard events to any other window or force a system layout change.
        USER32.SetForegroundWindow(handle)
        foreground = USER32.GetForegroundWindow() == handle
        evidence["foreground_is_owned_probe"] = foreground
        layout = USER32.GetKeyboardLayout(USER32.GetWindowThreadProcessId(handle, None))
        evidence["keyboard_language"] = f"{(layout or 0) & 0xffff:04x}"
        evidence["ime_composition_committed"] = False
        if foreground and (layout or 0) & 0xffff == 0x0804:
            editor = USER32.FindWindowExW(handle, None, "Scintilla", None)
            from round2 import message
            first_bytes = message(editor, 2006)

            def key(code):
                if not editor or USER32.GetForegroundWindow() != handle:
                    raise RuntimeError("Keyboard input stopped: the probe lost the foreground")
                USER32.keybd_event(code, 0, 0, 0)
                USER32.keybd_event(code, 0, 2, 0)

            for code in map(ord, "NIHAO"):
                key(code)
                time.sleep(0.04)
            evidence["composition_screenshot"] = capture(handle, output / "ime-composition.png")
            key(0x20)
            time.sleep(0.45)
            evidence["committed_unicode_bytes"] = message(editor, 2006) - first_bytes
            if evidence["committed_unicode_bytes"] == len("你好".encode()):
                evidence["ime_composition_committed"] = capture(handle, output / "ime-committed.png")
                message(editor, 2176)
                evidence["ime_single_undo"] = message(editor, 2006) == first_bytes and not message(editor, 2159)
        (output / "input-evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
        print(json.dumps(evidence))
    finally:
        if handle:
            USER32.PostMessageW(handle, 0x0010, 0, 0)
        try:
            child.wait(timeout=6)
        except subprocess.TimeoutExpired:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    main()
