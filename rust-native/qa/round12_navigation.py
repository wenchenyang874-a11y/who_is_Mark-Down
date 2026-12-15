"""Exercise the sidebar controls, active document markers and narrow overlay."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from capture_hwnd import capture
from round2 import event, message, spawn
from round2_dialogs import file_dialog
from round3 import TV_COUNT, TV_EXPAND, TV_STATE, activate, tree_children
from round6_editing import focus_of
from round8_appearance import apply, begin, select_theme
from round9_appearance import text
from round10_workspace import close
from smoke import USER32, wait_until


USER32.ChildWindowFromPointEx.argtypes = (w.HWND, w.POINT, w.UINT)
USER32.ChildWindowFromPointEx.restype = w.HWND
USER32.ScreenToClient.argtypes = (w.HWND, ct.POINTER(w.POINT))


def click(button):
    assert USER32.PostMessageW(button, 0x00F5, 0, 0)


def click_row_whitespace(tree, index):
    pane = w.RECT()
    assert USER32.GetClientRect(tree, ct.byref(pane))
    height = message(tree, 0x111C)
    coordinates = (index * height + height // 2) << 16 | (pane.right - 7)
    message(tree, 0x0201, 1, coordinates)
    message(tree, 0x0202, 0, coordinates)


def check_disclosure(tree, root, host, output):
    # Hit the painted chevron rather than sending TVM_EXPAND directly.
    scale = USER32.GetDpiForWindow(tree) / 96
    xy = (message(tree, 0x111C) // 2) << 16 | round(15 * scale)
    for expanded in (False, True):
        message(tree, 0x0201, 1, xy)
        message(tree, 0x0202, 0, xy)
        assert bool(message(tree, TV_STATE, root, 32) & 32) == expanded
        if not expanded:
            shot(host, output)


def shot(host, output):
    assert USER32.RedrawWindow(host, None, None, 0x0185)
    assert capture(host, output)


def top_child(host, control):
    bounds = w.RECT()
    assert USER32.GetWindowRect(control, ct.byref(bounds))
    point = w.POINT((bounds.left + bounds.right) // 2, (bounds.top + bounds.bottom) // 2)
    assert USER32.ScreenToClient(host, ct.byref(point))
    return USER32.ChildWindowFromPointEx(host, point, 1)


def exercise(exe, out):
    folder = out / "产品交付"
    alpha = folder / "方案" / "设计记录.md"
    beta = folder / "验收" / "设计记录.md"
    for path, title in [(alpha, "项目方案"), (beta, "验收记录")]:
        path.parent.mkdir(parents=True)
        path.write_text(
            f"# {title}\n\n项目交付前的 Markdown 记录。\n\n"
            "## 主要事项\n\n- [x] 确认目录结构\n\n"
            "### 文档评审\n\n确认作者与发布日期。\n\n## 归档清单\n\n整理工作区。\n",
            encoding="utf-8",
        )
    child, host, editor, _, log = spawn(exe, out, alpha)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        item = lambda control: USER32.GetDlgItem(host, control)
        workspace, recent, outline = [item(control) for control in (154, 155, 156)]
        toggle, folder_button = item(153), item(107)
        assert all((workspace, recent, outline, toggle, folder_button))
        regular = message(item(102), 0x31)
        assert regular and message(folder_button, 0x31) == regular
        for title in ("Markdown 源文", "预览"):
            label = USER32.FindWindowExW(host, None, "Static", title)
            assert label and message(label, 0x31) == regular
        settings = begin(child, host)
        select_theme(settings, 1)
        assert apply(child, settings, log, close=True)["palette"] == "light"
        click(item(150))
        wait_until(lambda: USER32.IsWindowVisible(folder_button), child)
        shot(host, out / "workspace-empty.png")

        click(folder_button)
        file_dialog(child, folder, folder=True)
        wait_until(lambda: message(workspace, TV_COUNT) == 3, child)
        root = tree_children(workspace, 0)[0]
        check_disclosure(workspace, root, host, out / "workspace-folded.png")
        first, second = tree_children(workspace, root)
        assert not tree_children(workspace, first) and not tree_children(workspace, second)
        message(workspace, TV_EXPAND, 2, first)
        message(workspace, TV_EXPAND, 2, second)
        wait_until(lambda: message(workspace, TV_COUNT) == 5, child)
        listed = [tree_children(workspace, directory)[0] for directory in (first, second)]
        is_bold = lambda tree, item: bool(message(tree, TV_STATE, item, 16) & 16)
        marks = [is_bold(workspace, node) for node in listed]
        assert sum(marks) == 1
        original = listed[marks.index(True)]
        other = listed[marks.index(False)]
        click_row_whitespace(workspace, 2 + 2 * marks.index(False))
        wait_until(lambda: message(workspace, 0x110A, 9) == other, child)
        activate(workspace, other)
        wait_until(lambda: is_bold(workspace, other), child)
        assert not is_bold(workspace, original) and not message(editor, 2159)
        icon_list = message(workspace, 0x1108)
        assert icon_list and icon_list == message(recent, 0x1108)
        assert all(top_child(host, control) == control for control in (item(150), folder_button, workspace))
        shot(host, out / "workspace-light.png")

        click(item(151))
        wait_until(lambda: USER32.IsWindowVisible(recent) and message(recent, TV_COUNT) == 2, child)
        recent_items = tree_children(recent, 0)
        active_index = [is_bold(recent, node) for node in recent_items].index(True)
        shot(host, out / "recent-light.png")
        click_row_whitespace(recent, 1 - active_index)
        wait_until(lambda: is_bold(recent, recent_items[1 - active_index]), child)
        assert tree_children(recent, 0) == recent_items

        settings = begin(child, host)
        select_theme(settings, 8)
        assert apply(child, settings, log, close=True)["palette"] == "midnight"
        assert message(workspace, 0x1108) and message(workspace, 0x1108) != icon_list
        assert top_child(host, recent) == recent
        shot(host, out / "recent-dark.png")
        click(item(152))
        wait_until(lambda: USER32.IsWindowVisible(outline) and message(outline, TV_COUNT) == 4, child)
        shot(host, out / "outline-dark.png")
        check_disclosure(outline, tree_children(outline, 0)[0], host, out / "outline-folded.png")

        assert USER32.MoveWindow(host, 48, 48, 610, 620, True)
        wait_until(lambda: not USER32.IsWindowVisible(outline), child)
        assert text(toggle) == "展开侧栏"
        shot(host, out / "collapsed.png")
        click(toggle)
        wait_until(lambda: USER32.IsWindowVisible(outline), child)
        assert text(toggle) == "隐藏侧栏"
        assert all(top_child(host, control) == control for control in (item(152), toggle, outline))
        panel_bounds, label_bounds = w.RECT(), w.RECT()
        label = USER32.FindWindowExW(host, None, "Static", "Markdown 源文")
        assert USER32.GetWindowRect(item(157), ct.byref(panel_bounds))
        assert label and USER32.GetWindowRect(label, ct.byref(label_bounds))
        assert label_bounds.left >= panel_bounds.right
        shot(host, out / "outline-overlay.png")
        assert USER32.PostMessageW(outline, 0x0100, 0x09, 0)
        wait_until(lambda: focus_of(host) == editor, child)
        assert USER32.PostMessageW(outline, 0x0100, 0x1B, 0)
        wait_until(lambda: not USER32.IsWindowVisible(outline), child)
        assert text(toggle) == "展开侧栏"
        wait_until(lambda: event(log, "sidebar_visibility", lambda row:
                   row["details"] == {"overlay": True, "visible": False}), child)
        # An icon-only toggle must still respond to keyboard activation.
        for visible in (True, False):
            assert USER32.PostMessageW(toggle, 0x0100, 0x20, 1)
            assert USER32.PostMessageW(toggle, 0x0101, 0x20, 0xC0000001)
            wait_until(lambda: bool(USER32.IsWindowVisible(outline)) == visible, child)
        assert USER32.PostMessageW(host, 0x0112, 0xF030, 0)
        wait_until(lambda: USER32.IsZoomed(host), child)
        shot(host, out / "maximized.png")
        return {"regular_labels": True, "disclosure_clicks": True,
                "toggle_space": True,
                "native_folder_button": True, "lazy_tree_and_active_document": True,
                "duplicate_name_and_recent_order": True, "icon_palette_switch": True,
                "workspace_and_recent_click_in_blank_space": True,
                "narrow_overlay_drawn_above_editor": True, "narrow_overlay_tab_and_escape": True}
    finally:
        close(child, host, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    evidence = exercise(args.exe.resolve(), output)
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
