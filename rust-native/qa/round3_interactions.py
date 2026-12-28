"""Exercise native checkbox and heading hit targets on a synthetic document."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from round2 import command, event, message, spawn, terminal
from round3 import activate, tree_children
from smoke import USER32, wait_until
from capture_hwnd import capture

USER32.GetDpiForWindow.argtypes = (w.HWND,)
USER32.GetDpiForWindow.restype = w.UINT


def click(preview, x, y):
    dpi = USER32.GetDpiForWindow(preview) / 96
    coordinate = (int(y * dpi) << 16) | int(x * dpi)
    message(preview, 0x0201, 1, coordinate)
    message(preview, 0x0202, 0, coordinate)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    fixture = out / "任务与折叠.md"
    original = ("- [ ] 本地任务\r\n\r\n# 第一章\r\n\r\n## 子章节\r\n\r\n正文\r\n\r\n"
                "# 第二章\r\n\r\n" + "用于滚动的段落。\r\n\r\n" * 70).encode("utf-8")
    fixture.write_bytes(original)
    child, host, editor, preview, log = spawn(args.exe.resolve(), out, fixture)
    evidence = {}
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        # The page starts at 42 DIP and the content is centered on wide
        # previews. The old (31, 31) hit the paper margin even on v2.2.2.
        rect = w.RECT()
        assert USER32.GetClientRect(preview, ct.byref(rect))
        width = rect.right * 96 / USER32.GetDpiForWindow(preview)
        left = max(34, min(width * .075, 50), (width - 740) / 2)
        caret = message(editor, 2008)
        click(preview, left + 9, 52)
        wait_until(lambda: message(editor, 2159) != 0, child)
        assert message(editor, 2008) == caret
        message(editor, 2176)
        wait_until(lambda: message(editor, 2159) == 0, child)
        wait_until(lambda: event(log, "preview_first_draw", lambda row: row["details"]["revision"] > 1), child)
        click(preview, left + 9, 52)
        wait_until(lambda: message(editor, 2159) != 0, child)
        command(host, 103)
        wait_until(lambda: event(log, "save_completed"), child)
        assert fixture.read_bytes() == original.replace(b"[ ]", b"[x]", 1)
        evidence["checkbox_one_byte_and_one_undo"] = True

        saved_revision = event(log, "save_requested")["details"]["revision"]
        wait_until(lambda: event(log, "preview_first_draw", lambda row: row["details"]["revision"] >= saved_revision), child)
        assert capture(host, out / "before-fold.png")
        click(preview, left - 11, 111)
        wait_until(lambda: event(log, "preview_heading_fold", lambda row: row["details"]["collapsed"]), child)
        assert capture(host, out / "folded.png")
        assert not message(editor, 2159)
        command(host, 152)
        outline = wait_until(lambda: USER32.GetDlgItem(host, 156), child)

        def first_section():
            # Before the posted command runs, the hidden tree has a temporary root.
            if USER32.IsWindowVisible(outline) and (roots := tree_children(outline, 0)):
                return tree_children(outline, roots[0])
            return []

        section = wait_until(first_section, child)[0]
        activate(outline, section)
        wait_until(lambda: event(log, "outline_navigate", lambda row: row["details"]["revealed"] == 1), child)
        assert not message(editor, 2159)
        evidence["outline_reveals_folded_ancestor"] = True
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
