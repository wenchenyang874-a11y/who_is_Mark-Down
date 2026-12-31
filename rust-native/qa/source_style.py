"""Exercise only isolated WIMD processes, placed without activation on a second monitor."""
import argparse
from ctypes import wintypes as w
import json
import statistics
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

from PIL import Image
from capture_hwnd import capture
from motion import box, check_display, cpu, place, private_mib, secondary_display, shot
from round2 import USER32 as u, event, message, spawn, terminal
from smoke import records, wait_until

u.GetDlgItem.argtypes = [w.HWND, w.INT]
u.GetDlgItem.restype = w.HWND
u.GetWindowLongW.argtypes = [w.HWND, w.INT]
u.SetWindowLongW.argtypes = [w.HWND, w.INT, w.LONG]
u.EnableWindow.argtypes = [w.HWND, w.BOOL]

SAMPLE = """# 城市声音采集

## 现场录音

清晨六点，从**旧桥**沿河岸往东走。

> 留一段环境音，方便后期衔接。

- [x] 桥下的流水声
- [ ] 早市开门的声音

第一段记作 ~river_01.wav~。

回到[现场录音](#现场录音)。

~~~md
# 示例标题
~~~

## 素材归档

保存原始文件和录音笔记。

""".replace("~", chr(96)).replace("\n", "\r\n")


@contextmanager
def session(exe, out, source, work, theme="light", mode="split", *, family=None):
    state = out / "state"
    state.mkdir(parents=True, exist_ok=False)
    # The hidden startup must receive WM_SIZE after showing, just like normal startup.
    config = dict(mode=mode, open_mode=mode, width=1100, height=700,
                  sidebar="recent" if mode == "editor" else "outline", sidebar_visible=mode != "editor")
    (state / "window.json").write_text(json.dumps(config), encoding="utf-8")
    appearance = dict(theme=theme)
    if family:
        appearance["editor"] = dict(family=family, points=12)
    (state / "appearance.json").write_text(json.dumps(appearance), encoding="utf-8")
    text = source.encode("utf-8")
    doc = out / "声音手册.md"
    doc.write_bytes(text)
    startup = subprocess.STARTUPINFO(dwFlags=subprocess.STARTF_USESHOWWINDOW, wShowWindow=0)
    child, host, ed, pv, log = spawn(exe, out, doc, startupinfo=startup)
    try:
        # SWP_NOACTIVATE alone does not guard the application's startup SetFocus.
        # Only our hidden test editor is disabled until that call has completed.
        no_activate = 0x08000000
        u.SetWindowLongW(host, -20, u.GetWindowLongW(host, -20) | no_activate)
        assert u.GetWindowLongW(host, -20) & no_activate
        u.EnableWindow(ed, False)
        wait_until(lambda: event(log, "window_shown"), child)
        assert not u.IsWindowVisible(host)
        u.EnableWindow(ed, True)
        place(host, work, 1160, 720)
        wait_until(lambda: message(ed, 2006) == len(text), child)
        if mode == "split":
            wait_until(lambda: event(log, "preview_first_draw"), child)
            wait_until(lambda: any(r["stage"] == "markdown_parsed" and r["details"]["blocks"] > 0
                                   for r in records(log)), child)
        check_display(host, work)
        assert u.GetForegroundWindow() != host
        yield child, host, ed, pv, log
        assert message(ed, 2006) == len(text)
        assert message(ed, 2159) == 0
        assert doc.read_bytes() == text
    finally:
        if child.poll() is None:
            # Only the synthetic document may be marked clean on a failed assertion.
            message(ed, 2014)
            u.PostMessageW(host, 0x10, 0, 0)
            terminal(child, out)
        assert child.returncode == 0, child.returncode


def exercise(exe, out, work, theme, mode):
    text = SAMPLE + "🙂 录音笔记 " * 5000 + "\r\n\r\n# 末尾标题\r\n"
    raw = text.encode("utf-8")
    with session(exe, out, text, work, theme, mode) as (child, host, ed, pv, log):
        def style(i):
            return message(ed, 2010, i)

        def check(word, expected):
            word = word.encode("utf-8")
            start = raw.index(word)
            for i in range(start, start + len(word)):
                assert style(i) == expected, (i, word, style(i), expected)

        wait_until(lambda: style(2) == 1, child, 4)
        if mode == "split":
            assert message(u.GetDlgItem(host, 156), 0x1105) == 4
        for word, expected in [("#", 5), ("城市声音", 1), ("清晨", 0), ("**", 5),
                               ("环境音", 2), ("river_01.wav", 3), ("# 示例标题", 3),
                               ("[现场录音]", 4), ("[x]", 5)]:
            check(word, expected)
        assert message(ed, 2174) == 0  # no undo action from styling
        assert len({message(ed, 2481, style_id) for style_id in range(6)}) == 6
        assert len({message(ed, 2485, style_id) for style_id in range(6)}) == 1
        assert message(ed, 2008) == 0 and message(ed, 2009) == 0
        time.sleep(.26)
        check_display(host, work)
        print(theme, mode, "composited", shot(host, "screen", out), flush=True)
        assert capture(host, out / "window.png")
        # Replacing a marker must clear its role, including UTF-8 continuation bytes.
        message(ed, 2160, 0, 1)
        message(ed, 0x102, ord("文"))
        wait_until(lambda: style(4) == 0, child, 4)
        assert message(ed, 2006) == len(raw) + 2
        message(ed, 2176)
        wait_until(lambda: style(2) == 1, child, 4)
        assert message(ed, 2159) == 0
        assert message(ed, 2174) == 0
        if mode == "editor":
            assert event(log, "source_styled")
            message(host, 0x111, 121)
            wait_until(lambda: event(log, "preview_first_draw"), child)
        message(ed, 2025, len(raw))
        last = raw.index("末尾标题".encode())
        wait_until(lambda: style(last) == 1, child, 4)
        message(ed, 2160, last, last + 6)
        assert message(ed, 2008) == last + 6 and message(ed, 2009) == last
        message(ed, 2025, 0)
        wait_until(lambda: message(ed, 2152) == 0, child)
        place(host, work, 618, 588)
        time.sleep(.27)
        assert capture(host, out / "narrow.png")
        place(host, work, 1160, 720)
        check("城市声音", 1)
        assert len([r for r in records(log) if r["stage"] == "source_snapshot"]) <= 6
        print(theme, mode, "ok", flush=True)


def wrap_regression(exe, out, work, theme):
    # Keep line 52 outside the initial styling overscan. Scintilla must wrap it
    # before any colors arrive, exactly as when scrolling into a new paragraph.
    prefix = "# 录音笔记\r\n" + ("风景" * 40 + "\r\n") * 4 + "记录。\r\n" * 45 + "\r\n"
    rows = ["- 位于目标角度方向上的人在说话，这是**目标声源**；",
            "- 侧面的电视在播放节目，这是**干扰声源**；",
            "- 记录[现场录音](notes/recording-01.md)和 **标记**。",
            "> 连续中文没有空格的句子，另有🙂、`inline code`和长链接。",
            "An English line with **bold** words and a [link](notes.md)."]
    text = prefix + "\r\n".join(rows) + "\r\n\r\n" + "下一段。\r\n" * 65
    first = prefix.count("\n")
    marker = text.encode().index(b"**")
    closing = text.encode().index(b"**", marker + 2)
    with session(exe, out, text, work, theme) as (child, host, ed, _, _):
        dpi = u.GetDpiForWindow(host)
        left, _, right, _ = box(ed)
        width = min(work[2] - work[0], 1160 + 2 * (round(392 * dpi / 96) - (right - left)))
        place(host, work, width, 720)
        time.sleep(.3)
        assert message(ed, 2010, marker) == 0

        def layout():
            return [(message(ed, 2235, i), message(ed, 2220, i + 1) - message(ed, 2220, i))
                    for i in range(first, first + len(rows))]

        def verify(stage, expected=None):
            time.sleep(.15)
            check_display(host, work)
            assert u.GetForegroundWindow() != host
            visible = shot(host, stage, out)
            if not visible:
                assert capture(host, out / (stage + ".png"))
            with Image.open(out / (stage + ".png")) as frame:
                bad = sum(n for n, rgb in frame.convert("RGB").getcolors(frame.width * frame.height)
                          if rgb == (255, 0, 254))
            actual = layout()
            print(theme, stage, dpi, visible, "pixels", bad, "wrap / reserved", actual, flush=True)
            assert not bad and all(lines == height for lines, height in actual), (stage, actual)
            if expected is not None:
                assert actual == expected

        before = layout()
        assert before[0][0] > 1 and all(lines == height for lines, height in before)
        message(ed, 2613, message(ed, 2220, first - 2))
        wait_until(lambda: message(ed, 2010, marker) == 5, child)
        verify("styled", before)
        message(ed, 2160, marker, marker + 2)
        message(ed, 0x102, ord("中"))
        wait_until(lambda: message(ed, 2010, closing + 1) == 0, child)
        verify("edited")
        message(ed, 2176)
        wait_until(lambda: message(ed, 2010, marker) == 5, child)
        verify("undo", before)
        place(host, work, width - 130, 720)
        verify("narrow")
        place(host, work, width, 720)
        verify("restored", before)


def measure(exe, out, text, work):
    with session(exe, out, text, work) as (child, host, ed, pv, log):
        ready = wait_until(lambda: event(log, "preview_first_draw",
                           lambda row: row["details"]["revision"] > 0), child)
        # Distinguish the initial background line wrapping from steady idle.
        time.sleep(2)
        before = cpu(child)
        time.sleep(2)
        idle = cpu(child) - before
        result = dict(dpi=u.GetDpiForWindow(host), startup_ms=ready["elapsed_ms"],
                      process_ms=ready["process_elapsed_ms"], idle_cpu_ms=idle,
                      private_mib=private_mib(child), parse_ms=event(log, "markdown_parsed")["details"]["parse_ms"])

        def sample(name, action, count):
            times = []
            start = cpu(child)
            for i in range(count):
                tic = time.perf_counter_ns()
                action(i)
                # Include paint dispatch, not display scanout or IME conversion.
                u.UpdateWindow(ed)
                times.append((time.perf_counter_ns() - tic) / 1e6)
                time.sleep(.012)
            result[name + "_median_ms"] = statistics.median(times)
            result[name + "_p95_ms"] = sorted(times)[int(.95 * (count - 1))]
            result[name + "_cpu_ms"] = cpu(child) - start
            result[name + "_samples"] = times

        u.UpdateWindow.argtypes = u.IsWindowVisible.argtypes
        sample("scroll", lambda i: message(ed, 2613, 3 * i), 72)
        message(ed, 2613, 0)
        time.sleep(.2)
        message(ed, 2025, text.encode().index("清晨".encode()))
        message(ed, 2078)
        try:
            sample("input", lambda _: message(ed, 0x102, ord("文")), 48)
        finally:
            message(ed, 2079)
        wait_until(lambda: event(log, "preview_first_draw",
                   lambda row: row["details"]["revision"] > ready["details"]["revision"]), child)
        assert message(ed, 2006) == len(text.encode()) + 48 * 3
        message(ed, 2176)
        wait_until(lambda: message(ed, 2159) == 0, child)
        time.sleep(.3)
        return result


def benchmark(exe, baseline, out, work):
    body = ("清晨**旧桥**，参考[本地笔记](note.md)。\r\n\r\n"
            "> 收录河岸的流水声。\r\n\r\n- [ ] 记录时间和地点\r\n\r\n")
    text = "".join(f"## 第 {i} 节\r\n\r\n" + body * 25 for i in range(200))
    samples = {"base": [], "new": []}
    for i, label in enumerate(["base", "new", "new", "base", "base", "new", "new", "base"]):
        result = measure(baseline if label == "base" else exe, out / f"{i}-{label}", text, work)
        samples[label].append(result)
        (out / "samples.json").write_text(json.dumps(samples), encoding="utf-8")
        print(i, label, result["startup_ms"], result["input_median_ms"], result["scroll_median_ms"], flush=True)
    summary = {name: {key: round(statistics.median(x[key] for x in rows), 3)
                      for key in rows[0] if not key.endswith("_samples")}
               for name, rows in samples.items()}
    summary.update(bytes=len(text.encode()), samples=4)
    (out / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(summary, flush=True)


def heading_stress(exe, out, work):
    # Changing a heading exercises a different path from plain paragraph edits.
    text = "".join(f"## 第 {i} 节\r\n\r\n清晨**旧桥**，参考[本地笔记](note.md)。\r\n\r\n"
                   "> 收录河岸的流水声。\r\n\r\n- [ ] 记录时间和地点\r\n\r\n"
                   for i in range(5000))
    with session(exe, out, text, work) as (child, host, ed, pv, log):
        def last(revision):
            return wait_until(lambda: event(log, "preview_first_draw",
                              lambda row: row["details"]["revision"] > revision), child, 18)

        first = last(0)
        tree = u.GetDlgItem(host, 156)
        assert message(tree, 0x1105) == 5000
        first_handle = message(tree, 0x110A, 0)
        samples = []
        for _ in range(6):
            before = cpu(child)
            time.sleep(1)
            samples.append(cpu(child) - before)
        message(ed, 2025, 3)
        start = time.perf_counter()
        message(ed, 0x102, ord("文"))
        changed = last(first["details"]["revision"])
        edit_ms = 1000 * (time.perf_counter() - start)
        stable = message(tree, 0x110A, 0) == first_handle
        check_display(host, work)
        assert capture(host, out / "renamed.png")
        assert message(ed, 2006) == len(text.encode()) + 3
        start = time.perf_counter()
        message(ed, 2176)
        last(changed["details"]["revision"])
        undo_ms = 1000 * (time.perf_counter() - start)
        stable = stable and message(tree, 0x110A, 0) == first_handle
        assert message(tree, 0x1105) == 5000
        result = dict(heading_ms=edit_ms, undo_ms=undo_ms, idle_cpu_ms=samples, same_handle=stable)
        print(result, flush=True)
        (out / "heading.json").write_text(json.dumps(result), encoding="utf-8")


def main():
    args = argparse.ArgumentParser()
    args.add_argument("exe", type=Path)
    args.add_argument("output", type=Path)
    args.add_argument("--baseline", type=Path)
    args.add_argument("--headings", action="store_true")
    args.add_argument("--wrap", action="store_true")
    opts = args.parse_args()
    work = secondary_display()
    print("secondary work area", work, flush=True)
    exe, out = opts.exe.resolve(), opts.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    if opts.wrap:
        for theme in ["rose", "dark"]:
            wrap_regression(exe, out / theme, work, theme)
        return
    if opts.headings:
        heading_stress(exe, out, work)
        return
    if opts.baseline:
        benchmark(exe, opts.baseline.resolve(), out, work)
        return
    for theme in ["light", "midnight", "rose"]:
        exercise(exe, out / theme, work, theme, "split")
    exercise(exe, out / "editor", work, "dark", "editor")


if __name__ == "__main__":
    main()
