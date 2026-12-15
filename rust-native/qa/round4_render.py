"""Probe rich preview links and compare repeated native repaint on one machine."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path
from statistics import median
from time import perf_counter

from PIL import Image

from capture_hwnd import capture
from round2 import event, message, spawn, terminal
from round3_interactions import click
from smoke import USER32, wait_until


USER32.RedrawWindow.argtypes = (w.HWND, ct.c_void_p, w.HANDLE, w.UINT)
USER32.RedrawWindow.restype = w.BOOL
USER32.GetClientRect.argtypes = (w.HWND, ct.POINTER(w.RECT))
USER32.OpenClipboard.argtypes = (w.HWND,)
USER32.OpenClipboard.restype = w.BOOL
USER32.CloseClipboard.restype = w.BOOL
USER32.GetClipboardSequenceNumber.restype = w.DWORD


def repaint(preview):
    assert USER32.RedrawWindow(preview, None, None, 0x0101)


def preview_picture(host, preview, output):
    frame, pane = w.RECT(), w.RECT()
    assert USER32.GetWindowRect(host, ct.byref(frame))
    assert USER32.GetWindowRect(preview, ct.byref(pane))
    assert capture(host, output)
    with Image.open(output) as picture:
        return picture.crop((pane.left - frame.left, pane.top - frame.top,
                             pane.right - frame.left, pane.bottom - frame.top))


def preview_margin(width):
    return max(34.0, min(50.0, width * 0.075), (width - 740.0) / 2.0)


def light_code_rail(picture, scale):
    margin = preview_margin(picture.width / scale)
    left, right = round((margin + 12) * scale), picture.width - round((margin + 12) * scale)
    start, end = left + round(7 * scale), left + round(17 * scale)
    track = right - round(15 * scale)
    thumb = (101, 117, 129)
    for y in range(round(65 * scale), picture.height):
        if (picture.getpixel((track, y)) != thumb
                and all(picture.getpixel((x, y)) == thumb for x in range(start, end))):
            return (start + end) // 2, track, y
    raise AssertionError("Could not find the horizontal code scrollbar")


def link_click(host, preview, snapshot):
    picture = preview_picture(host, preview, snapshot)
    scale = USER32.GetDpiForWindow(preview) / 96
    # Match fully drawn link ink, well below the introductory emoji. The link
    # spans multiple lines, so take a point on its second or later line.
    ink = [(x, y) for y in range(int(55 * scale), min(picture.height, int(180 * scale)))
           for x in range(int(20 * scale), picture.width)
           if all(abs(a - b) <= 5 for a, b in zip(picture.getpixel((x, y)), (26, 82, 166)))]
    assert len(ink) > 40, "rich link color did not appear in the captured viewport"
    x, y = ink[len(ink) * 3 // 4]
    click(preview, (x + 0.5) / scale, (y + 0.5) / scale)


def rich_window(exe, out):
    out.mkdir()
    fixture = out / "行内渲染.md"
    source = ("🙂 **粗体**、*斜体*、~~删除线~~、`代码`。\r\n"
              "["
              + "这是换行后的中文链接，点击后应定位到第二个同名标题。" * 5
              + "](#%E5%90%8C%E5%90%8D-1)\r\n\r\n"
              "| 表头 | 样式 |\r\n| --- | ---: |\r\n| 条目 | **粗体** |\r\n\r\n"
              "## 同名\r\n\r\n第一处\r\n\r\n## 同名\r\n\r\n第二处\r\n\r\n"
              + "用于提供滚动空间。\r\n\r\n" * 80)
    fixture.write_bytes(source.encode())
    expected = max(index for index, line in enumerate(source.splitlines()) if line == "## 同名")
    child, host, editor, preview, log = spawn(exe, out, fixture)
    try:
        first = wait_until(lambda: event(log, "preview_first_draw"), child)
        repaint(preview)
        reuse = wait_until(lambda: event(log, "preview_text_layout_reused"), child)
        assert reuse["details"]["hits"] > 0 and reuse["details"]["built"] == 0
        caret = message(editor, 2008)
        link_click(host, preview, out / "rich-preview.png")
        navigation = wait_until(lambda: event(log, "preview_fragment_navigate"), child)
        assert navigation["details"]["line"] == expected
        assert message(editor, 2008) == caret and not message(editor, 2159)
        assert fixture.read_bytes() == source.encode()
        return {"wrapped_link_after_emoji": True, "heading_line": expected,
                "initial_layouts": first["details"]["text_layouts_built"],
                "reused_layouts": reuse["details"]["hits"]}
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0


def copy_while_clipboard_is_busy(exe, out):
    out.mkdir()
    fixture = out / "代码块.md"
    fixture.write_text("```rust\nlet value = 42;\n```\n", encoding="utf-8")
    child, host, editor, preview, log = spawn(exe, out, fixture)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        pane = w.RECT()
        assert USER32.GetClientRect(preview, ct.byref(pane))
        scale = USER32.GetDpiForWindow(preview) / 96
        if not USER32.OpenClipboard(None):
            raise ct.WinError(ct.get_last_error())
        before = USER32.GetClipboardSequenceNumber()
        try:
            width = pane.right / scale
            click(preview, width - preview_margin(width) - 27, 62)
            copy = wait_until(lambda: event(log, "preview_code_copy"), child)
            assert not copy["details"]["success"] and copy["details"]["hresult"]
            assert copy["details"]["bytes"] == len("let value = 42;\n")
            assert USER32.GetClipboardSequenceNumber() == before
        finally:
            assert USER32.CloseClipboard()
        assert not message(editor, 2159)
        return True
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0


def sample(exe, fixture, out):
    out.mkdir()
    child, host, _, preview, log = spawn(exe, out, fixture)
    try:
        first = wait_until(lambda: event(log, "preview_first_draw"), child)
        parsed = wait_until(lambda: event(log, "markdown_parsed"), child)
        repaint(preview)
        repaint_times = []
        for _ in range(24):
            start = perf_counter()
            repaint(preview)
            repaint_times.append((perf_counter() - start) * 1000)
        return {"first_screen_ms": first["elapsed_ms"], "parse_and_model_ms": parsed["details"]["parse_ms"],
                "paint_roundtrip_ms": repaint_times}
    finally:
        USER32.PostMessageW(host, 0x0010, 0, 0)
        assert terminal(child, out) == 0


def compare(baseline, candidate, out, pairs):
    fixture = out / "长篇富文本.md"
    fixture.write_text("".join(
        f"## 章节 {index:04d}\n\n"
        "**中文粗体**，*强调*，~~删除~~，`code_🙂`，[目录](#章节-0042)。\n\n"
        "| 键 | 值 | 数量 |\n| --- | :---: | ---: |\n| 条目 | **说明** | 42 |\n\n"
        for index in range(2000)
    ), encoding="utf-8")
    samples = {"baseline": [], "candidate": []}
    programs = [("baseline", baseline), ("candidate", candidate)]
    for pair in range(pairs):
        order = programs if pair % 2 == 0 else list(reversed(programs))
        for label, exe in order:
            result = sample(exe, fixture, out / f"{label}-{pair + 1:02d}")
            samples[label].append(result)
    summary = {label: {
        "first_screen_median_ms": round(median(row["first_screen_ms"] for row in rows), 3),
        "parse_and_model_median_ms": round(median(row["parse_and_model_ms"] for row in rows), 3),
        "paint_roundtrip_median_ms": round(median(t for row in rows for t in row["paint_roundtrip_ms"]), 3),
    } for label, rows in samples.items()}
    return {"fixture_bytes": fixture.stat().st_size, "pairs": pairs, "samples": samples, "summary": summary}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--pairs", type=int, default=6)
    parser.add_argument("--test-busy-clipboard", action="store_true",
                        help="Also exercise contention on a desktop with clipboard access")
    args = parser.parse_args()
    out, exe = args.output.resolve(), args.exe.resolve()
    out.mkdir(parents=True, exist_ok=False)
    evidence = {"interaction": rich_window(exe, out / "interaction")}
    if args.test_busy_clipboard:
        evidence["interaction"]["code_copy_handles_busy_clipboard"] = copy_while_clipboard_is_busy(exe, out / "clipboard-busy")
    if args.baseline:
        evidence["benchmark"] = compare(args.baseline.resolve(), exe, out, args.pairs)
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps({"interaction": evidence["interaction"],
                      "benchmark": evidence.get("benchmark", {}).get("summary")}))


if __name__ == "__main__":
    main()
