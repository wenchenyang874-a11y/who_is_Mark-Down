"""Exercise recovery and workspace paging with a disposable profile and files."""
import json
from pathlib import Path
import sys

from round2 import event, message, spawn
from round2_dialogs import file_dialog
from round3 import TV_COUNT, activate, tree_children
from round9_appearance import text
from round12_navigation import click, click_row_whitespace, shot
from smoke import USER32, matching_window, wait_until


def run(exe, out):
    out.mkdir()
    doc = out / "原件.md"
    doc.write_bytes(b"Original")
    drafts = out / "state" / "Drafts"
    children = []

    def start(name, file=None):
        child, host, editor, _, log = spawn(exe, out, file, name)
        children.append(child)
        wait_until(lambda: event(log, "preview_first_draw"), child)
        return child, host, editor

    def edit(child, editor):
        message(editor, 0x102, ord("X"), 1)
        wait_until(lambda: message(editor, 2006) == 9, child)
        return wait_until(lambda: next(drafts.glob("*.txt"), None), child)

    def close(child, host, discard=False):
        USER32.PostMessageW(host, 0x10, 0, 0)
        if discard:
            dialog = wait_until(lambda: matching_window(child.pid, "#32770"), child)
            USER32.PostMessageW(dialog, 273, 7, 0)
        assert child.wait(timeout=5) == 0

    try:
        large = out / "大文件.md"
        large.write_bytes(b"some words and numbers 0123456789\n" * 32000)
        size = large.stat().st_size
        child, host, editor = start("save-race", large)
        wait_until(lambda: message(editor, 2006) == size, child)
        message(editor, 0x102, ord("A"), 1)
        message(editor, 2175)  # SCI_EMPTYUNDOBUFFER separates the next undo group.
        assert USER32.PostMessageW(host, 273, 103, 0)
        assert USER32.PostMessageW(editor, 0x102, ord("B"), 1)
        saved = wait_until(lambda: event(out / "save-race.jsonl", "save_completed"), child)
        assert not saved["details"]["current"] and large.stat().st_size == size + 1
        assert "*" in text(host) and message(editor, 2006) == size + 2
        message(editor, 2176)  # SCI_UNDO
        wait_until(lambda: "*" not in text(host), child)
        assert message(editor, 2006) == size + 1
        close(child, host)
        print("PASS save older revision, keep typing, undo to disk version", flush=True)

        owner, _, editor = start("owner", doc)
        wait_until(lambda: message(editor, 2006) == 8, owner)
        copy = edit(owner, editor)
        expected = copy.read_bytes()
        assert expected.replace(b"X", b"") == b"Original"
        other, host, second = start("other")
        close(other, host)
        assert copy.exists()
        owner.terminate()
        owner.wait(timeout=5)
        child, host, editor = start("recovery")
        wait_until(lambda: message(editor, 2006) == 9, child)
        assert bytes(message(editor, 2007, i) & 255 for i in range(9)) == expected
        assert "*" in text(host)
        shot(host, out / "recovered.png")
        close(child, host, True)
        assert not copy.exists() and doc.read_bytes() == b"Original"
        print("PASS crash recovery, live lock, original and discard", flush=True)

        child, host, editor = start("workspace", doc)
        wait_until(lambda: message(editor, 2006) == 8, child)
        copy = edit(child, editor)
        USER32.PostMessageW(host, 273, 103, 0)
        wait_until(lambda: not copy.exists(), child)
        assert doc.read_bytes() == expected
        item = lambda code: USER32.GetDlgItem(host, code)
        history = out / "state" / "recent.json"
        sibling_doc = out / "other.md"
        sibling_doc.write_bytes(b"Sibling")
        sibling, sibling_host, sibling_editor = start("sibling", sibling_doc)
        wait_until(lambda: message(sibling_editor, 2006) == 7, sibling)
        close(sibling, sibling_host)
        click(item(151))
        wait_until(lambda: message(item(155), TV_COUNT) == 3, child)
        click(item(150))
        wait_until(lambda: USER32.IsWindowVisible(item(107)), child)
        for count in (4, 2):
            history.write_text(json.dumps([str(out / f"{i}.md") for i in range(count)]), "utf8")
            click(item(151))
            wait_until(lambda: message(item(155), TV_COUNT) == count, child)
            click(item(150))
            wait_until(lambda: USER32.IsWindowVisible(item(107)), child)
        print("PASS save cleanup and recent membership", flush=True)
        folder = out / "项目"
        folder.mkdir()
        for i in reversed(range(1502)):
            (folder / f"{i:04}.md").touch()
        click(item(107))
        file_dialog(child, folder, folder=True)
        tree = item(154)
        wait_until(lambda: message(tree, TV_COUNT) == 258, child)
        root = tree_children(tree, 0)[0]
        for target in (514, 770, 1026, 1282, 1503):
            last = tree_children(tree, root)[-1]
            if target == 514:
                message(tree, 0x110B, 5, last)  # TVGN_FIRSTVISIBLE
                top = message(tree, 0x110A, 5)
                rows = [root] + tree_children(tree, root)
                shot(host, out / "more.png")
                click_row_whitespace(tree, rows.index(last) - rows.index(top))
            else:
                activate(tree, last)
            wait_until(lambda: message(tree, TV_COUNT) == target, child)
        activate(tree, tree_children(tree, root)[-1])
        wait_until(lambda: "1501.md" in text(host), child)
        shot(host, out / "last.png")
        replacement = out / "另一个目录"
        replacement.mkdir()
        (replacement / "new.md").touch()
        click(item(107))
        file_dialog(child, replacement, folder=True)
        wait_until(lambda: message(tree, TV_COUNT) == 2, child)
        activate(tree, tree_children(tree, tree_children(tree, 0)[0])[0])
        wait_until(lambda: "new.md" in text(host), child)
        close(child, host)
        print("PASS 1502 files, five continuations, sorted final row")
    finally:
        for child in children:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
