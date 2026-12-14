"""Real mouse and screen regression for rapid Appearance Apply, Save and Cancel."""

import argparse
import ctypes as ct
import hashlib
import json
import msvcrt
import time
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image

from round2 import message, spawn
from round8_appearance import apply, begin, item, select_theme
from round10_workspace import close
from round18_viewer_placement import monitor_work, other_monitor, work_area
from round21_flicker import box_of, grab, owns_point, sample, user32, visible_box
from smoke import USER32, records, wait_until

APPLY, SAVE, CANCEL, STATUS = 407, 1, 2, 406
THEMES = {"light": 1, "dark": 2, "rose": 4}
CASES = ("burst", "save", "cancel", "apply-save", "apply-cancel", "failed-save")
user32.GetCursorPos.argtypes = (ct.POINTER(w.POINT),)
user32.GetAsyncKeyState.argtypes = (ct.c_int,)
user32.SetWindowPos.argtypes = (w.HWND, w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.UINT)
user32.IsWindowEnabled.argtypes = (w.HWND,)


def cursor():
    p = w.POINT()
    assert user32.GetCursorPos(ct.byref(p))
    return p.x, p.y


def read_status(handle):
    text = ct.create_unicode_buffer(160)
    # GetWindowTextW cannot read another process's static control text.
    message(handle, 0x000D, len(text), ct.addressof(text))
    return text.value


def exercise(case, window, child, log, output):
    other = other_monitor(window)
    work = monitor_work(other) if other else work_area(window)
    assert user32.SetWindowPos(window, w.HWND(-1), work.left + 45, work.top + 55, 0, 0, 0x11)
    time.sleep(0.15)
    buttons = {key: item(window, key) for key in (APPLY, SAVE, CANCEL)}
    status = item(window, STATUS)
    cards = [box_of(item(window, i)) for i in (450, 458)]
    save_x, save_y, save_w, save_h = box_of(buttons[SAVE])
    cancel_x, cancel_y, cancel_w, cancel_h = box_of(buttons[CANCEL])
    left = min(x for x, _, _, _ in cards)
    top = min(y for _, y, _, _ in cards)
    box = left, top, cancel_x + cancel_w - left, cancel_y + cancel_h - top
    if not visible_box(window, box):
        raise RuntimeError(f"{case}: sample area is obscured")
    initial = expected = cursor()
    park = (cancel_x - 3, cancel_y + cancel_h // 2)
    assert owns_point(window, *park) and not user32.GetAsyncKeyState(1) & 0x8000
    events = []

    def move(point):
        nonlocal expected
        if cursor() != expected or not owns_point(window, *point):
            raise RuntimeError("Pointer moved independently or target was obscured")
        assert user32.SetCursorPos(*point)
        expected = point

    def click(key):
        button = buttons[key]
        x, y, width, height = box_of(button)
        point = (x + width // 2, y + height // 2)
        move(point)
        hit = user32.WindowFromPoint(w.POINT(*point))
        if hit != button and user32.IsWindowEnabled(button):
            raise RuntimeError("Click no longer targets the intended footer button")
        if user32.GetAsyncKeyState(1) & 0x8000:
            raise RuntimeError("Mouse button already down")
        user32.mouse_event(2, 0, 0, 0, None)
        try:
            time.sleep(0.014)
        finally:
            user32.mouse_event(4, 0, 0, 0, None)
        events.append(key)

    def read():
        if not USER32.IsWindowVisible(window) or not visible_box(window, box):
            return None
        image = Image.frombytes("RGB", box[2:], grab(box), "raw", "BGRX")
        if not USER32.IsWindowVisible(window) or not visible_box(window, box):
            return None
        # Each thumbnail must survive while a footer action is running.
        body = tuple(hashlib.sha256(image.crop((
            x - left + 8, y - top + 6, x - left + width - 8, y - top + height - 6
        )).tobytes()).digest() for x, y, width, height in cards)
        save = image.getpixel((save_x - left + save_w // 5, save_y - top + save_h // 2))
        neutral = image.getpixel((cancel_x - left + cancel_w // 5, cancel_y - top + cancel_h // 2))
        return body, save, neutral

    started = len(records(log))
    waits = case in ("apply-save", "apply-cancel", "failed-save")
    busy_visible = False

    def action():
        nonlocal busy_visible
        if case == "burst":
            for _ in range(14):
                click(APPLY)
                time.sleep(0.029)
        elif waits:
            # Contend only our isolated profile's real interprocess file lock.
            with (output / "state" / "appearance.lock").open("r+b") as lock:
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                try:
                    click(SAVE if case == "failed-save" else APPLY)
                    wait_until(lambda: any(r["stage"] == "appearance_requested" for r in records(log)[started:]), child)
                    if case != "failed-save":
                        click(SAVE if case == "apply-save" else CANCEL)
                    time.sleep(0.38)
                    busy_visible = "正在" in read_status(status)
                    if case == "failed-save":
                        wait_until(lambda: any(r["stage"] == "appearance_save_failed" for r in records(log)[started:]), child)
                finally:
                    msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            time.sleep(0.10)
            click(SAVE if case == "save" else CANCEL)
        time.sleep(0.20)

    try:
        move(park)
        time.sleep(0.14)
        baseline = read()
        assert baseline and baseline[1] != baseline[2], "Save must have a distinct primary fill"
        frames, start, end = sample(read, action)
        # A disappearing window after Save or Cancel is the requested outcome.
        visible = bool(USER32.IsWindowVisible(window))
        during = [v for a, b, v in frames if start <= a <= b <= end]
        stages = [row["stage"] for row in records(log)[started:]]
        result = {
            "frames": len(frames), "during": len(during), "clicks": events,
            "save_lost_accent": sum(v[1] == baseline[2] for v in during),
            "page_changed": sum(v[0] != baseline[0] for v in during),
            "window_open": visible, "requests": stages.count("appearance_requested"),
            "saved": stages.count("appearance_saved"), "failed": stages.count("appearance_save_failed"),
            "busy_visible": busy_visible,
            "error_visible": visible and "无法保存" in read_status(status),
        }
        expected_requests = result["requests"] >= 2 if case == "burst" else result["requests"] == int(case != "cancel")
        expected_failure = int(case == "failed-save")
        result["passed"] = (
            expected_requests and result["saved"] + expected_failure == result["requests"]
            and result["failed"] == expected_failure and result["error_visible"] == bool(expected_failure)
            and visible == (case in ("burst", "failed-save"))
            and not result["save_lost_accent"] and not result["page_changed"]
            and (not waits or result["busy_visible"])
        )
        return result
    finally:
        if cursor() == expected:
            user32.SetCursorPos(*initial)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--theme", choices=THEMES, default="rose")
    parser.add_argument("--case", choices=CASES, action="append")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    fixture = output / "appearance-footer.md"
    fixture.write_text("# 外观按钮回归\n\n合成文档。\n", encoding="utf-8")
    child, host, _, _, log = spawn(args.exe.resolve(), output, fixture)
    results = {}
    try:
        wait_until(lambda: any(r["stage"] == "preview_first_draw" for r in records(log)), child)
        window = begin(child, host)
        select_theme(window, THEMES[args.theme])
        assert apply(child, window, log)["palette"] == args.theme
        for case in args.case or CASES:
            window = begin(child, host)
            results[case] = exercise(case, window, child, log, output)
            print(case, json.dumps(results[case]), flush=True)
            (output / "report.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
            if USER32.IsWindowVisible(window):
                USER32.PostMessageW(window, 0x0010, 0, 0)
                wait_until(lambda: not USER32.IsWindowVisible(window), child)
        return int(not all(case["passed"] for case in results.values()))
    finally:
        close(child, host, output)


if __name__ == "__main__":
    raise SystemExit(main())
