"""Test preferences. --offscreen skips desktop composition and hit testing."""
import json
from pathlib import Path
import sys
import time

from PIL import Image
from capture_hwnd import capture
from round2 import command, event, message, spawn
from round2_dialogs import file_dialog
from round8_appearance import apply, begin, item, select_theme, set_text
from round9_appearance import text
from round10_workspace import close, fixture, profile
from round21_flicker import box_of, grab, visible_box
from smoke import WNDENUMPROC, USER32, matching_window, wait_until


def screen(host, output):
    time.sleep(.4)
    if "--offscreen" in sys.argv:
        assert capture(host, output)
        return None
    x, y, w, h = box_of(host)
    box = x+16, y+16, w-32, h-32
    assert visible_box(host, box), "Window obscured"
    frame = Image.frombytes("RGB", box[2:], grab(box), "raw", "BGRX")
    frame.save(output)
    return frame


def layer_for(host):
    layers = []

    @WNDENUMPROC
    def collect(hwnd, _):
        if USER32.GetWindow(hwnd, 4) == host and USER32.IsWindowVisible(hwnd):
            if USER32.GetWindowLongW(hwnd, -20) & 0x8080020 == 0x8080020:
                layers.append(hwnd)
        return True
    USER32.EnumWindows(collect, 0)
    return layers[0] if layers else None


def run(exe, out):
    out.mkdir(parents=True)
    doc, picture = fixture(out)
    other = out / "other.md"
    other.write_text("# Two", encoding="utf8")
    child, host, editor, preview, log = spawn(exe, out, doc)
    try:
        wait_until(lambda: event(log,"window_shown"), child)
        wait_until(lambda: doc.name in text(item(host, 830)), child)
        wait_until(lambda: "CPU" in text(item(host, 831)), child)
        message(editor, 2025, 2)
        wait_until(lambda: "列 3" in text(item(host, 832)), child)
        # PrintWindow repaints the label and masks stale pixels copied by MoveWindow.
        label = item(host, 833)
        for state in (3, 9, 3, 9):
            USER32.ShowWindowAsync(host, state)
            wait_until(lambda: bool(USER32.IsZoomed(host)) == (state == 3), child)
            time.sleep(.35)
            assert USER32.IsWindowVisible(label) and text(label)
            pixels = grab((0, 0, 180, 20), label)
            strip = Image.frombytes("RGB", (180, 20), pixels, "raw", "BGRX")
            strip.save(out / f"status-{state}.png")
            low, high = strip.convert("L").getextrema()
            assert high-low > 30, "Status label disappeared on resize"
        x, y, width, height = box_of(host)
        scale = USER32.GetDpiForWindow(host) / 96
        for dip in (720, 770, 820):
            USER32.MoveWindow(host, x, y, round(dip * scale), height, True)
            assert USER32.IsWindowVisible(item(host, 830)), dip
        USER32.MoveWindow(host, x, y, width, height, True)
        print("PASS footer, width thresholds and maximized message")
        command(host, 824)
        dlg = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        message(item(dlg, 10), 0x186, 3)
        command(dlg, 10 | (1 << 16))
        entry = item(dlg, 12)
        wait_until(lambda: text(entry) == "Ctrl+S", child)
        USER32.PostMessageW(entry, 256, 116, 1)
        wait_until(lambda: "占用" in text(item(dlg, 13)), child)
        assert message(item(dlg, 10), 0x18b) > 30
        screen(dlg, out/"keys.png")
        with Image.open(out/"keys.png") as frame:
            w, h = frame.size
            rows = frame.crop((w//10, h//4, w//2, 3*h//4)).convert("L")
            lo, hi = rows.getextrema()
            assert hi-lo > 30, "Blank shortcut rows"
        command(dlg, 14)
        wait_until(lambda: text(entry) == "未设置", child)
        command(dlg, 15)
        wait_until(lambda: text(entry) == "Ctrl+S", child)
        USER32.PostMessageW(entry, 256, 113, 1)
        wait_until(lambda: text(entry) == "F2", child)
        command(dlg, 1)
        wait_until(lambda: not USER32.IsWindow(dlg), child)
        command(host, 823)
        settings = out/"state"/"window.json"
        wait_until(lambda: settings.exists() and json.loads(settings.read_bytes())["open_mode"] == "preview", child)
        assert json.loads(settings.read_bytes())["bindings"]["103"] == 113
        print("PASS conflict and save")
        command(host, 102)
        file_dialog(child, other)
        wait_until(lambda: other.name in text(item(host, 830)) and not USER32.IsWindowVisible(editor), child)
        command(host, 122)
        wait_until(lambda: USER32.IsWindowVisible(editor), child)
        command(host, 108)
        time.sleep(.4)
        assert USER32.IsWindowVisible(editor)
        print("PASS open and reload")
        before = screen(host, out/"before.png")
        dialog = begin(child, host)
        command(dialog, 432)
        wait_until(lambda: USER32.IsWindowVisible(item(dialog, 417)), child)
        command(dialog, 417)
        file_dialog(child, picture)
        command(dialog, 439)
        set_text(item(dialog, 419), "100")
        apply(child, dialog, log, close=True)
        assert profile(out)["background"]["global"]
        after = screen(host, out/"global.png")
        if before:
            assert before.getpixel((80, 260)) != after.getpixel((80, 260))
            assert before.getpixel((450, 2)) != after.getpixel((450, 2))
        layer = wait_until(lambda: layer_for(host), child)
        x, y, w, h = box_of(host)
        old = box_of(layer)
        assert abs(w-old[2]) < 30 and abs(h-old[3]) < 30, old
        USER32.MoveWindow(host, x+24, y+24, w-80, h-80, True)
        time.sleep(.4)
        moved = box_of(layer)
        assert moved == (old[0]+24, old[1]+24, old[2]-80, old[3]-80), (old,moved)
        dialog = begin(child, host)
        command(dialog, 432)
        wait_until(lambda: USER32.IsWindowVisible(item(dialog, 439)), child)
        screen(dialog, out/"settings.png")
        command(dialog, 2)
        wait_until(lambda: not USER32.IsWindow(dialog), child)
        print("PASS wallpaper geometry and settings")
    finally:
        close(child, host, out)
    child, host, editor, preview, log = spawn(exe, out, other, label="restart")
    try:
        wait_until(lambda: event(log,"window_shown"), child)
        wait_until(lambda: other.name in text(item(host, 830)) and not USER32.IsWindowVisible(editor), child)
        command(host, 122)
        wait_until(lambda: USER32.IsWindowVisible(editor), child)
        USER32.PostMessageW(editor, 258, ord("!"), 1)
        USER32.PostMessageW(editor, 256, 113, 1)
        wait_until(lambda: b"!" in other.read_bytes(), child)
        wait_until(lambda: layer_for(host), child)
        dialog = begin(child, host)
        command(dialog, 432)
        wait_until(lambda: USER32.IsWindowVisible(item(dialog, 439)), child)
        set_text(item(dialog, 419), "0")
        select_theme(dialog, 2)
        apply(child, dialog, log, close=True)
        wait_until(lambda: not layer_for(host), child)
        command(host, 824)
        dlg = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        command(dlg, 16)
        screen(dlg, out/"keys-dark.png")
        command(dlg, 1)
        wait_until(lambda: not USER32.IsWindow(dlg), child)
        wait_until(lambda: not json.loads(settings.read_bytes())["bindings"], child)
        command(host, 825)
        about = wait_until(lambda: matching_window(child.pid, "#32770"), child)
        assert "WIMD" in text(about)
        wait_until(lambda: USER32.IsWindowVisible(about), child)
        def about_body():
            control = None
            while control := USER32.FindWindowExW(about, control, "Static", None):
                if "WIMD   v" in text(control):
                    return True
            return False
        wait_until(about_body, child)
        time.sleep(.3)
        assert capture(about, out/"about.png")
        USER32.PostMessageW(about, 0x10, 0, 0)
        wait_until(lambda: not USER32.IsWindow(about), child)
        print("PASS restored shortcut, mode, wallpaper, zero opacity and About")
    finally:
        close(child, host, out)


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:3]))
