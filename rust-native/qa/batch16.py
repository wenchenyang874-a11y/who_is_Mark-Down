"""Stress the source search, snapshot sharing and startup timing on an isolated document."""
from pathlib import Path
import sys

from round2 import command, event, message, records, spawn
from round6_editing import focus_of, set_text, text
from smoke import USER32, wait_until


def run(exe, out):
    out.mkdir()
    path = out / "dense.md"
    source = ("a" * 128 + "\n") * 8192
    size = source.count("a")
    path.write_bytes(source.encode())
    child, host, editor, _, log = spawn(exe, out, path)
    try:
        for stage in ("input_message_loop_ready", "preview_first_draw", "first_frame_begin"):
            row = wait_until(lambda: event(log, stage), child)
            assert row["process_elapsed_ms"] >= row["elapsed_ms"] >= 0
            print(stage, row["process_elapsed_ms"], row["elapsed_ms"], flush=True)
        command(host, 171)
        query = wait_until(lambda: USER32.GetDlgItem(host, 180), child)
        wait_until(lambda: focus_of(host) == query, child)

        def check(label):
            wait_until(lambda: text(USER32.GetDlgItem(host, 188)) == label, child)

        set_text(query, "a")
        check(f"{size} 处")
        for button, ordinal in ((183, 1), (182, size), (183, 1)):
            message(USER32.GetDlgItem(host, button), 0xF5)
            check(f"{ordinal}/{size}")
            assert message(editor, 2008) == (1 if ordinal == 1 else len(source) - 1)
        set_text(query, "absent")
        check("无匹配")
        message(editor, 0x102, ord("X"), 1)
        set_text(query, "X")
        check("1/1")
        wait_until(lambda: event(log, "draft_write_done", lambda r: r["details"]["ok"]), child)
        snapshots = [r["details"]["revision"] for r in records(log)
                     if r["stage"] == "source_snapshot" and r["details"]["bytes"] == len(source)]
        assert len(snapshots) == len(set(snapshots)) == 2, snapshots
        assert next((out / "state" / "Drafts").glob("*.txt")).read_bytes() == b"X" + source[1:].encode()
        assert path.read_bytes() == source.encode()
        print("PASS", size, "matches, wrap, shared snapshots", snapshots)
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
