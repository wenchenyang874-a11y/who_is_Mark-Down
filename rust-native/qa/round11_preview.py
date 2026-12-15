"""Compare real native preview captures and verify the updated code controls."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
import json
from pathlib import Path

from round2 import command, event, message, spawn
from round3_interactions import click
from round4_render import light_code_rail, preview_margin, preview_picture, repaint
from round8_appearance import apply, begin, select_theme
from round10_workspace import close
from smoke import USER32, wait_until


def capture_themes(exe, output, source):
    output.mkdir()
    child, host, editor, preview, log = spawn(exe, output, source)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        frame = w.RECT()
        assert USER32.GetWindowRect(host, ct.byref(frame))
        scale = USER32.GetDpiForWindow(host) / 96
        assert USER32.MoveWindow(host, frame.left, frame.top, round(1090 * scale), round(870 * scale), True)
        command(host, 125)
        command(host, 153)
        images = {}
        for index, name in [(1, "light"), (2, "dark")]:
            settings = begin(child, host)
            select_theme(settings, index)
            assert apply(child, settings, log, close=True)["palette"] == name
            assert USER32.RedrawWindow(host, None, None, 0x0185)
            images[name] = preview_picture(host, preview, output / f"{name}.png")
        assert not message(editor, 2159)
        return images, scale
    finally:
        close(child, host, output)


def code_controls(exe, output):
    output.mkdir()
    source = output / "宽代码.md"
    code = 'let message = "' + "abcdefghijklmnopqrstuvwxyz " * 12 + '";\n'
    source.write_text(f"```rust\n{code}```\n", encoding="utf-8")
    original = source.read_bytes()
    child, host, editor, preview, log = spawn(exe, output, source)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        repaint(preview)
        before = preview_picture(host, preview, output / "code-start.png")
        pane = w.RECT()
        dpi = USER32.GetDpiForWindow(preview)
        assert USER32.GetClientRect(preview, ct.byref(pane))
        width = pane.right * 96 / dpi
        margin = preview_margin(width)
        right = width - margin - 12
        _, track, y = light_code_rail(before, dpi / 96)
        at_track = (y << 16) | track
        message(preview, 0x0201, 1, at_track)
        message(preview, 0x0202, 0, at_track)
        scroll = wait_until(lambda: event(log, "preview_code_scroll"), child)
        assert scroll["details"]["offset"] > 0
        repaint(preview)
        after = preview_picture(host, preview, output / "code-scrolled.png")
        assert before.tobytes() != after.tobytes()
        click(preview, right - 15, 62)
        copied = wait_until(lambda: event(log, "preview_code_copy"), child)["details"]
        assert copied["bytes"] == len(code.encode()) and source.read_bytes() == original
        assert copied["success"] or copied["hresult"] == -2147024891, copied
        assert not message(editor, 2159)
        return copied
    finally:
        close(child, host, output)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--baseline", type=Path, required=True)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    source = output / "Markdown 排版示例.md"
    source.write_text(
        "# 设计周报\n\n"
        "本周完成了预览排版的调整。用一行 `cargo test` 校验修改，再核对[交付清单](#交付清单)。"
        "这是一个包含中英文、行内代码、引用和其他常见 Markdown 元素的实际预览样本。\n\n"
        "> 第一次读文档就能看出层级。代码示例和说明各有位置，页面宽时，正文依然保持易读的行长。\n\n"
        "## 本周进度\n\n"
        "| 工作 | 负责人 | 已完成 |\n| :--- | :---: | ---: |\n"
        "| 预览排版 | 林 | 6 |\n| 性能回归 | 周 | 4 |\n| 发布验证 | 林 | 2 |\n\n"
        "```rust\n// Record the latest layout revision.\nfn report(revision: u64) {\n"
        '    println!("Markdown preview: {revision}");\n}\n```\n\n'
        "## 交付清单\n\n- [x] 检查浅色与深色主题\n- [ ] 复核分栏预览\n\n"
        "### 发布说明\n\n保留 Markdown 源文、预览导航和导出功能。\n",
        encoding="utf-8",
    )
    original = source.read_bytes()
    old, baseline_scale = capture_themes(args.baseline.resolve(), output / "baseline", source)
    new, scale = capture_themes(args.exe.resolve(), output / "candidate", source)
    assert baseline_scale == scale
    left = range(round(12 * scale), round(80 * scale))
    top = range(round(20 * scale), round(80 * scale))
    for name in old:
        previous, current = old[name], new[name]
        assert previous.size == current.size and current.width / scale > 850
        # The first glyph/heading indicator is inset from the left when the view is wide.
        paper_before, paper_after = previous.getpixel((1, 1)), current.getpixel((1, 1))
        assert any(previous.getpixel((x, y)) != paper_before for x in left for y in top)
        assert all(current.getpixel((x, y)) == paper_after for x in left for y in top)
        assert current.tobytes() != previous.tobytes()
    assert source.read_bytes() == original
    evidence = {"before_after": ["light", "dark"], "centered_wide_reading_column": True,
                "wide_code_scroll": True, "copy": code_controls(args.exe.resolve(), output / "code")}
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
