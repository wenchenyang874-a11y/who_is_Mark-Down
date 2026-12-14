"""Run navigation and workspace workflows in isolated owned Windows controls."""
import argparse
import ctypes as ct
from ctypes import wintypes as w
import hashlib
import json
from pathlib import Path
import subprocess
import time

from round2 import command, event, message, terminal
from smoke import USER32, matching_window, wait_until
from capture_hwnd import capture

USER32.GetDlgItem.argtypes = (w.HWND, ct.c_int)
USER32.GetDlgItem.restype = w.HWND
USER32.IsWindowVisible.argtypes = (w.HWND,)
USER32.MoveWindow.argtypes = (w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.BOOL)

TV_GETNEXT = 0x110A
TV_EXPAND = 0x1102
TV_SELECT = 0x110B
TV_COUNT = 0x1105
TV_STATE = 0x1127
ROOT, NEXT, CHILD, CARET = 0, 1, 4, 9


def tree_children(tree, item):
    first = message(tree, TV_GETNEXT, CHILD if item else ROOT, item or 0)
    output = []
    while first:
        output.append(first)
        first = message(tree, TV_GETNEXT, NEXT, first)
    return output


def activate(tree, item):
    message(tree, TV_SELECT, CARET, item)
    message(tree, 0x0100, 0x0D)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    project = output / "工作区"
    nested = project / "子目录"
    nested.mkdir(parents=True)
    (nested / "ignore.txt").write_text("not markdown")
    opened = nested / "章节.md"
    main_path = project / "主文档.md"
    text = (
        "# 中文目录\n\n开头\n\n## 同名段落\n\n" +
        "一段长文档内容。\n\n" * 70 +
        "## 同名段落\n\n保存后仍有第二个同名章节。\n\n" +
        "### 子标题\n\n" + "后文。\n\n" * 45 +
        "```markdown\n# 假标题\n```\n"
    )
    second = [index for index, line in enumerate(text.splitlines()) if line == "## 同名段落"][1]
    main_path.write_bytes(text.encode())
    opened.write_bytes("# 另一个文档\n\n正文\n".encode())
    before = hashlib.sha256(main_path.read_bytes()).digest()
    log = output / "run.jsonl"
    app = subprocess.Popen([str(args.exe.resolve()), str(main_path), "--workspace", str(project),
                            "--log", str(log), "--state-dir", str(output / "state")])
    host = None
    evidence = {}
    try:
        host = wait_until(lambda: matching_window(app.pid, "WimdNativeProbe"), app)
        tree = wait_until(lambda: USER32.GetDlgItem(host, 154), app)
        recent = wait_until(lambda: USER32.GetDlgItem(host, 155), app)
        outline = wait_until(lambda: USER32.GetDlgItem(host, 156), app)
        edit = wait_until(lambda: USER32.FindWindowExW(host, None, "Scintilla", None), app)
        preview = wait_until(lambda: USER32.FindWindowExW(host, None, "WimdNativeProbePreview", None), app)
        wait_until(lambda: event(log, "editor_document_applied"), app)
        wait_until(lambda: message(tree, TV_COUNT) == 3 and USER32.IsWindowVisible(tree), app)
        root = tree_children(tree, 0)[0]
        folder, _ = tree_children(tree, root)
        assert not tree_children(tree, folder)
        message(tree, TV_EXPAND, 2, folder)
        nested_item = wait_until(lambda: tree_children(tree, folder), app)[0]
        assert message(tree, TV_COUNT) == 4
        evidence["workspace_expands_only_on_demand"] = True

        command(host, 152)
        wait_until(lambda: (message(outline, TV_COUNT) == 4 and USER32.IsWindowVisible(outline)), app)
        title = tree_children(outline, 0)[0]
        first, duplicate = tree_children(outline, title)
        assert len(tree_children(outline, duplicate)) == 1

        # Formatting shifts byte offsets; a newline shifts line numbers too.
        # Both edits must preserve native rows and publish fresh jump targets.
        def check_body_edit(action, expected):
            previous = wait_until(lambda: event(log, "preview_first_draw"), app)
            action()
            draw = wait_until(lambda: event(log, "preview_first_draw", lambda row:
                              row["details"]["revision"] > previous["details"]["revision"]), app)
            assert tree_children(outline, title) == [first, duplicate]
            revision = draw["details"]["revision"]
            caret = message(edit, 2008)
            activate(outline, duplicate)
            wait_until(lambda: event(log, "outline_navigate", lambda row:
                       row["details"]["line"] == expected and row["details"]["revision"] == revision), app)
            assert message(edit, 2008) == caret

        body = "开头".encode()
        offset = text.encode().index(body)
        message(edit, 2160, offset, offset + len(body))
        check_body_edit(lambda: command(host, 172), second)  # Bold
        check_body_edit(lambda: message(edit, 2176), second)  # Undo
        message(edit, 2160, offset, offset)
        check_body_edit(lambda: message(edit, 2329), second + 1)  # Newline
        check_body_edit(lambda: message(edit, 2176), second)
        check_body_edit(lambda: message(edit, 2011), second + 1)  # Redo
        check_body_edit(lambda: message(edit, 2176), second)
        evidence["body_edits_preserve_rows_and_refresh_targets"] = True
        assert message(edit, 2152) >= second
        assert not message(edit, 2159)
        assert message(outline, TV_STATE, duplicate, 16) & 16
        assert capture(host, output / "outline.png")
        evidence["same_name_heading_navigation_preserves_caret"] = True

        command(host, 150)
        wait_until(lambda: USER32.IsWindowVisible(tree), app)
        assert tree_children(tree, folder) == [nested_item]
        activate(tree, nested_item)
        wait_until(lambda: message(edit, 2006) == opened.stat().st_size, app)
        command(host, 152)
        wait_until(lambda: message(outline, TV_COUNT) == 1, app)
        assert not tree_children(outline, tree_children(outline, 0)[0])
        assert hashlib.sha256(main_path.read_bytes()).digest() == before
        evidence["switch_document_removes_old_headings"] = True

        command(host, 151)
        wait_until(lambda: message(recent, TV_COUNT) == 2 and USER32.IsWindowVisible(recent), app)
        recent_first, recent_second = tree_children(recent, 0)
        activate(recent, recent_second)
        wait_until(lambda: message(edit, 2006) == main_path.stat().st_size, app)
        assert tree_children(recent, 0) == [recent_first, recent_second]
        evidence["recent_open_retains_visual_order"] = True

        command(host, 122)
        wait_until(lambda: not USER32.IsWindowVisible(preview), app)
        command(host, 152)
        wait_until(lambda: message(outline, TV_COUNT) == 4 and USER32.IsWindowVisible(outline), app)
        title = tree_children(outline, 0)[0]
        duplicate = tree_children(outline, title)[1]
        activate(outline, duplicate)
        wait_until(lambda: message(edit, 2152) >= second, app)
        assert not USER32.IsWindowVisible(preview)
        evidence["outline_works_in_editor_only"] = True

        USER32.MoveWindow(host, 50, 50, 560, 570, True)
        command(host, 152)
        wait_until(lambda: USER32.IsWindowVisible(outline), app)
        title = tree_children(outline, 0)[0]
        activate(outline, tree_children(outline, title)[1])
        wait_until(lambda: not USER32.IsWindowVisible(outline), app)
        evidence["narrow_outline_closes_after_navigation"] = True

        changed = "# 外部修订\n\n文件外部改动。\n".encode()
        main_path.write_bytes(changed)
        command(host, 108)
        wait_until(lambda: message(edit, 2006) == len(changed), app)
        evidence["manual_reload"] = True
    finally:
        if host:
            USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(app, output) == 0

    stored = json.loads((output / "state" / "recent.json").read_text(encoding="utf-8"))
    assert {Path(path).name for path in stored} == {main_path.name, opened.name}
    assert json.loads((output / "state" / "window.json").read_text(encoding="utf-8"))["sidebar"] == "outline"
    evidence["recent_and_sidebar_mode_persisted"] = True
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
