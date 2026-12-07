"""Verify stable picture slots, partial scrolling and repeated outline repaint."""

import argparse
import ctypes as ct
from ctypes import wintypes as w
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
import json
from pathlib import Path
from threading import Event, Thread

from PIL import Image, ImageChops

from capture_hwnd import capture
from round2 import command, event, message, spawn
from round4_render import preview_picture, repaint
from round10_workspace import close
from round13_scroll import bounds, point
from smoke import USER32, wait_until


def colors_box(image, rgb):
    mask = image.point([255 if index % 256 == channel else 0
                        for channel in rgb for index in range(256)])
    red, green, blue = mask.split()
    return ImageChops.multiply(ImageChops.multiply(red, green), blue).getbbox()


def delayed_picture(exe, out):
    out.mkdir()
    release = Event()
    requested = Event()
    green = (30, 174, 98)
    encoded = BytesIO()
    Image.new("RGB", (180, 440), green).save(encoded, "PNG")
    payload = encoded.getvalue()

    class Picture(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            requested.set()
            if release.wait(8):
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

    with ThreadingHTTPServer(("127.0.0.1", 0), Picture) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        fixture = out / "延迟图片.md"
        fixture.write_bytes((f"![延迟图](http://127.0.0.1:{server.server_port}/picture.png)\n\n"
                             "## 图后的正文\n\n" + "图片加载前后，这一段的位置应该一样。\n\n" * 58).encode())
        child, host, _, preview, log = spawn(exe, out, fixture)
        try:
            wait_until(requested.is_set, child)
            wait_until(lambda: event(log, "preview_assets_pending", lambda row: row["details"]["count"] == 1), child)
            before = preview_picture(host, preview, out / "image-pending.png")
            release.set()
            wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] == 1), child)
            after = preview_picture(host, preview, out / "image-ready.png")
            scale = USER32.GetDpiForWindow(preview) / 96
            stable = (0, round(234 * scale), after.width, after.height)
            assert before.crop(stable).tobytes() == after.crop(stable).tobytes()
            full = colors_box(after, green)
            assert full and full[3] - full[1] >= 175 * scale

            message(preview, 0x020A, (-120 & 0xffff) << 16)
            first = wait_until(lambda: event(log, "preview_scroll_mapped", lambda row:
                               row["details"]["row"] == 0 and row["details"]["offset_dip"] > 0), child)
            repaint(preview)
            clipped = preview_picture(host, preview, out / "image-partly-scrolled.png")
            part = colors_box(clipped, green)
            assert part and part[1] == 0 and 0 < part[3] < full[3] - full[1]
            message(preview, 0x020A, (120 & 0xffff) << 16)
            wait_until(lambda: event(log, "preview_scroll_mapped", lambda row:
                       row != first and row["details"]["row"] == 0 and row["details"]["offset_dip"] == 0), child)
            repaint(preview)
            restored = preview_picture(host, preview, out / "image-scroll-restored.png")
            assert colors_box(restored, green) == full
        finally:
            release.set()
            close(child, host, out)
            server.shutdown()
            thread.join()


def outline(exe, out):
    out.mkdir()
    fixture = out / "长目录.md"
    fixture.write_bytes("".join(
        f"# 第 {group:02} 章\n\n## 第 {group:02} 章的第一节\n\n内容。\n\n"
        f"## 第 {group:02} 章的第二节\n\n内容。\n\n" for group in range(50)
    ).encode())
    child, host, _, preview, log = spawn(exe, out, fixture)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        command(host, 152)
        outline = USER32.GetDlgItem(host, 156)
        wait_until(lambda: USER32.IsWindowVisible(outline) and message(outline, 0x1105) == 150, child)
        height = message(outline, 0x111C)
        r = w.RECT()
        assert USER32.GetClientRect(outline, ct.byref(r))
        x = r.right - 25
        for i in range(1, 11):
            message(outline, 0x0200, 0, point(x, height * i + height // 2))
            if i % 3 == 0:
                message(outline, 0x0201, 1, point(x, height * i + height // 2))
                message(outline, 0x0202, 0, point(x, height * i + height // 2))
        message(outline, 0x02A3, 0, 0)
        rail = USER32.GetDlgItem(host, 186)
        message(rail, 0x0100, 0x24)
        repaint(preview)
        message(rail, 0x0201, 1, point(5, 10))
        for y in range(24, 310, 11):
            message(rail, 0x0200, 1, point(5, y))
        message(rail, 0x0202, 0, point(5, 322))
        assert message(outline, 0x1105) == 150
        assert capture(host, out / "outline-after-hover-click-and-drag.png")
        window, pane = bounds(host), bounds(outline)
        with Image.open(out / "outline-after-hover-click-and-drag.png") as screenshot:
            tree = screenshot.crop((pane.left - window.left, pane.top - window.top,
                                    pane.right - window.left, pane.bottom - window.top))
            # Check each complete row has visible text, including rows the
            # user neither clicked nor hovered while the preview was dragged.
            for top in range(0, tree.height - height, height):
                row = tree.crop((22, top + 4, tree.width - 28, top + height - 3))
                assert any(high - low >= 28 for low, high in row.getextrema()), top
    finally:
        close(child, host, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    delayed_picture(args.exe.resolve(), out / "picture")
    outline(args.exe.resolve(), out / "outline")
    evidence = {"delayed_image_keeps_following_text_fixed": True,
                "wheel_shows_partial_picture": True,
                "outline_rows_survive_hover_click_and_preview_drag": True}
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
