"""Exercise the live background draft and the persisted preview in isolated state."""
from pathlib import Path
import sys
import time
from PIL import Image, ImageDraw
from round10_workspace import (apply, begin, close, command, event, file_dialog, item,
                                message, paint_evidence, profile, select_theme, set_text,
                                spawn, text, USER32, wait_until, matching_window)
from round12_navigation import shot
from round21_flicker import box_of


def main(exe, out):
    out.mkdir(parents=True, exist_ok=False)
    doc = out / "sample.md"
    doc.write_text("# 示例\n\n正文", encoding="utf8")
    picture = out / "山景.png"
    img = Image.new("RGB", (800, 340), "#5074c5")
    pen = ImageDraw.Draw(img)
    pen.ellipse((555, 55, 658, 158), fill="#ffd677")
    pen.polygon([(0, 340), (290, 120), (410, 236), (530, 140), (800, 330), (800, 340)], fill="#246579")
    img.save(picture)
    child, host, _, _, log = spawn(exe, out, doc)

    def page():
        s = begin(child, host)
        message(item(s, 432), 245)
        wait_until(lambda: USER32.IsWindowVisible(item(s, 417)), child)
        return s

    def snapshot(name):
        time.sleep(.15)
        shot(s, out / (name + ".png"))

    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        s = page()
        snapshot("empty")
        command(s, 417)
        file_dialog(child, picture)
        wait_until(lambda: event(log, "background_sample_finished"), child)
        slider = item(s, 434)
        width = box_of(slider)[2]
        for x, expected in [(0, "0"), (width, "100")]:
            message(slider, 513, 1, x)
            message(slider, 514, 0, x)
            assert text(item(s, 419)) == expected
            snapshot("draft" + expected)
        def sample(name):
            sx, sy, width, height = box_of(item(s, 433))
            left, top, _, _ = box_of(s)
            with Image.open(out / (name + ".png")) as frame:
                return frame.getpixel((sx - left + width // 2, sy - top + height // 2))

        assert sample("draft0") == sample("empty")
        assert sample("draft100") != sample("draft0")
        for page_id, visible in [(430, 450), (431, 402), (432, 417)] * 3:
            message(item(s, page_id), 245)
            for control in (450, 402, 417):
                assert bool(USER32.IsWindowVisible(item(s, control))) == (control == visible)
        assert text(item(s, 419)) == "100"
        assert not list((out / "state").glob("background-*.asset"))
        saved = apply(child, s, log)
        assert paint_evidence(log, child, saved["operation"])["background_drawn"]
        stored = profile(out)["background"]
        assert (out / "state" / stored["asset"]).read_bytes() == picture.read_bytes()
        command(s, 418)
        command(s, 2)
        wait_until(lambda: not matching_window(child.pid, "WimdAppearance"), child)
        assert profile(out)["background"] == stored
        s = page()
        snapshot("reopened")
        assert sample("reopened") == sample("draft100")
        select_theme(s, 8)
        apply(child, s, log)
        message(item(s, 432), 245)
        set_text(item(s, 419), "65")
        assert USER32.MoveWindow(s, 24, 24, 440, 460, True)
        snapshot("dark-narrow")
        bad = out / "bad.png"
        bad.write_bytes(b"invalid")
        command(s, 417)
        file_dialog(child, bad)
        command(s, 407)
        wait_until(lambda: event(log, "appearance_save_failed"), child)
        assert profile(out)["background"] == stored
        command(s, 418)
        apply(child, s, log, close=True)
        assert profile(out)["background"]["asset"] is None
        print("PASS draft, slider, apply, cancel, dark, invalid import, clear")
    finally:
        if dialog := matching_window(child.pid, "WimdAppearance"):
            command(dialog, 2)
        close(child, host, out)


if __name__ == "__main__":
    main(*[Path(arg).resolve() for arg in sys.argv[1:]])
