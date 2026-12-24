"""Cross-version profile and session test. Only the child sees this synthetic LocalAppData."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from round2 import event, message
from round9_appearance import text
from smoke import USER32, matching_window, wait_until


def run(exe, out):
    assert exe.name == "WIMD.exe" and not out.exists()
    old = out / "WIMD"
    new = out / "WIMD.v2"
    old.mkdir(parents=True)
    doc = out / "原件.md"
    doc.write_text("Original", encoding="utf8")
    legacy = json.dumps({
        "Appearance": {"Theme": 4, "EditorFontSize": 20},
        "FileOpenViewMode": 1, "RecentFiles": [{"Path": str(doc)}],
        "ShortcutOverrides": {"file.save": {"Key": "F2"}},
    }).encode()
    (old / "settings.json").write_bytes(legacy)
    token = "20261221000000-1314"
    request = old / "update-restart.request"
    request.write_text("restore:" + token, encoding="ascii")
    folder = old / "UpdateRestart" / token
    folder.mkdir(parents=True)
    snapshot = folder / ("1"*32 + ".json")
    draft = "中文😀 draft"
    snapshot.write_text(json.dumps({"DocumentPath": str(doc), "DocumentText": draft,
                                    "CaretOffset": 4, "ViewMode": "EditorAndPreview"}), encoding="utf8")
    for step in range(2):
        drafts = new / "Drafts"
        if step:
            # Force the first checkpoint to fail without touching the source snapshot.
            if drafts.is_dir():
                drafts.rmdir()
            drafts.write_bytes(b"blocked")
        log = out / f"launch{step}.jsonl"
        child = subprocess.Popen([exe, "--log", log, "--restore-update-session"],
                                 env=dict(os.environ, LOCALAPPDATA=str(out)))
        host = None
        try:
            host = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
            wait_until(lambda: event(log, "input_message_loop_ready"), child)
            editor = USER32.FindWindowExW(host, None, "Scintilla", None)
            wait_until(lambda: message(editor, 2006) == len(draft.encode()), child)
            assert bytes(message(editor, 2007, i) & 255 for i in range(len(draft.encode()))) == draft.encode()
            assert "*" in text(host), text(host)
            assert message(editor, 2008) == len("中文😀".encode()), message(editor, 2008)
            if step:
                wait_until(lambda: event(log, "draft_write_done",
                                        lambda r: not r["details"]["ok"]), child)
                assert json.loads(snapshot.read_bytes())["DocumentText"] == draft
                drafts.unlink()
            wait_until(lambda: not snapshot.exists(), child)
            assert any(p.read_bytes() == draft.encode() for p in drafts.glob("*.txt"))
            assert (new / "settings.v1.bak").read_bytes() == legacy
            assert json.loads((new/"appearance.json").read_bytes())["theme"] == "rose"
            assert json.loads((new/"window.json").read_bytes())["bindings"]["103"] == 113
            assert str(doc) in json.loads((new/"recent.json").read_bytes())
            if not step:
                assert (old/"settings.json").read_bytes() == legacy
                (old/"settings.json").write_bytes(b"{}")
                request.write_text("capture:" + token, encoding="ascii")
                assert message(host, 0x11, 0, 1)
                snapshot = next((new/"UpdateRestart"/token).glob("*.json"))
                assert json.loads(snapshot.read_bytes())["DocumentText"] == draft
                message(host, 0x16, 0, 1)
                assert not snapshot.exists() and USER32.IsWindow(host)
                assert "*" in text(host)
                assert message(host, 0x11, 0, 1) and snapshot.exists()
                message(host, 0x16, 1, 1)
                assert child.wait(timeout=5) == 0
                request.write_text("restore:" + token, encoding="ascii")
            else:
                USER32.PostMessageW(host, 0x10, 0, 0)
                dialog = wait_until(lambda: matching_window(child.pid, "#32770"), child)
                USER32.PostMessageW(dialog, 273, 7, 0)
                assert child.wait(timeout=5) == 0
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)
        assert doc.read_bytes() == b"Original"
    # Both WPF drive paths and canonical native paths must resolve to
    # the saved document. Never claim the snapshot before an actual load.
    for index, source in enumerate((str(doc), "\\\\?\\"+str(doc))):
        snapshot = folder / ("2"*32 + ".json")
        snapshot.write_text(json.dumps({"DocumentPath":source,"CaretOffset":3}), encoding="utf8")
        log = out / f"clean{index}.jsonl"
        child = subprocess.Popen([exe, "--log", log, "--restore-update-session"],
                                 env=dict(os.environ, LOCALAPPDATA=str(out)))
        try:
            host = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
            wait_until(lambda: not snapshot.exists(), child)
            editor = USER32.FindWindowExW(host, None, "Scintilla", None)
            assert message(editor, 2008) == 3 and message(editor, 2006) == 8
            assert "*" not in text(host)
            USER32.PostMessageW(host, 0x10, 0, 0)
            assert child.wait(timeout=5) == 0
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)
    # The secondary process has no --log override. Identify it only by
    # its own new diagnostic log under the synthetic data directory.
    for index in (3, 4):
        (folder / (str(index)*32 + ".json")).write_text(
            json.dumps({"DocumentPath":str(doc), "CaretOffset":index}), encoding="utf8")
    # Ordinary launch a day after installation must fan out all saved windows.
    os.utime(request, (time.time() - 86400,) * 2)
    child = subprocess.Popen([exe, "--log", out / "multi.jsonl"],
                             env=dict(os.environ, LOCALAPPDATA=str(out)))
    sibling = None
    try:
        host = wait_until(lambda: matching_window(child.pid, "WimdNativeProbe"), child)
        log = wait_until(lambda: next(new.glob("native-*.jsonl"), None), child)
        pid = int(log.stem.split("-")[-1])
        sibling = wait_until(lambda: matching_window(pid, "WimdNativeProbe"), child)
        wait_until(lambda: not list(folder.glob("*.json")), child)
        assert [message(USER32.FindWindowExW(h, None, "Scintilla", None), 2008)
                for h in (host, sibling)] == [4, 3]
        USER32.PostMessageW(sibling, 0x10, 0, 0)
        wait_until(lambda: not USER32.IsWindow(sibling), child)
        USER32.PostMessageW(host, 0x10, 0, 0)
        assert child.wait(timeout=5) == 0
    finally:
        if sibling and USER32.IsWindow(sibling):
            USER32.PostMessageW(sibling, 0x10, 0, 0)
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)
    print("PASS two-window restore and canceled shutdown")
    print("PASS v1 import, native recapture, restore, dirty prompt, UTF-16 caret and original bytes")


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
