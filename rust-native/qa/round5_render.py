"""Exercise offline typography, graphics, navigation, reading and PDF in Windows."""

import argparse
import ctypes as ct
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
from threading import Thread

from pypdf import PdfReader
import pypdfium2 as pdfium

from capture_hwnd import capture
from round2 import command, event, message, spawn, terminal
from round2_dialogs import file_dialog
from round4_render import light_code_rail, preview_picture, repaint
from smoke import USER32, matching_window, records, wait_until


SVG = ('<svg xmlns="http://www.w3.org/2000/svg" width="96" height="36">'
       '<rect width="96" height="36" rx="6" fill="#176036"/>'
       '<text x="10" y="24" font-family="Microsoft YaHei" font-size="16" fill="white">原生 SVG</text></svg>')


def stop(child, host, output):
    if dialog := matching_window(child.pid, "#32770"):
        command(dialog, 2)
    USER32.PostMessageW(host, 0x0010, 0, 0)
    assert terminal(child, output) == 0


def render_and_export(exe, output):
    output.mkdir()
    (output / "标记.svg").write_text(SVG, encoding="utf-8")
    from urllib.parse import quote
    data = "data:image/svg+xml," + quote(SVG, safe="")
    source = (
        "# 原生渲染与中文 PDF\n\n"
        r"行内公式 $x^2 + \sqrt{y}$ 和正文内嵌图 ![标记](标记.svg)。" "\n\n"
        r"$$\newcommand{\half}{\frac{1}{2}}\half + \begin{pmatrix}1 & 2 \\ 3 & 4\end{pmatrix}$$" "\n\n"
        f"![内嵌数据图]({data})\n\n"
        "```mermaid\nflowchart LR\n  A[中文节点] --> B[完成]\n```\n\n"
        "<details>\n<summary>展开详情</summary>\n\n折叠中的中文仍应导出。\n\n</details>\n\n"
        "<table><thead><tr><th>HTML 表头</th><th>数字</th></tr></thead>"
        "<tbody><tr><td>HTML 数据</td><td>42</td></tr></tbody></table>\n\n"
        "引用脚注[^备注]与[外部链接](https://example.com)。\n\n"
        "[^备注]: 脚注内容。\n\n"
        "## 分页表格\n\n| 条目表头 | 数量 |\n| --- | ---: |\n"
        + "".join(f"| 中文第 {index:03d} 条 | {index} |\n" for index in range(100))
    )
    fixture = output / "渲染文档.md"
    fixture.write_text(source, encoding="utf-8")
    original = sha256(fixture.read_bytes()).digest()
    child, host, _, _, log = spawn(exe, output, fixture)
    try:
        def graphics_ready():
            resolved = [row["details"] for row in records(log) if row["stage"] == "graphic_resolved"]
            return len([row for row in resolved if row.get("result") is None]) >= 5

        wait_until(graphics_ready, child, 25)
        wait_until(lambda: event(log, "preview_graphics_drawn", lambda row: row["details"]["count"] >= 5), child)
        assert capture(host, output / "原生公式图表与图片.png")
        command(host, 109)
        pdf = output / "中文渲染.pdf"
        file_dialog(child, pdf)
        result = wait_until(lambda: event(log, "pdf_export_finished"), child, 60)
        assert result["details"]["ok"], result
        assert sha256(fixture.read_bytes()).digest() == original
    finally:
        stop(child, host, output)

    document = PdfReader(pdf)
    pages = [page.extract_text() for page in document.pages]
    text = "\n".join(pages)
    assert len(pages) >= 3
    assert all(fragment in text for fragment in ("原生渲染与中文 PDF", "折叠中的中文仍应导出", "HTML 数据", "脚注内容", "中文第 099 条")), text[:500]
    assert sum("条目表头" in page for page in pages) >= 2, "table header did not repeat"
    fonts = {}
    for page in document.pages:
        for font in page["/Resources"].get("/Font", {}).values():
            resolved = font.get_object()
            for face in resolved.get("/DescendantFonts", [resolved]):
                face = face.get_object()
                descriptor = face.get("/FontDescriptor")
                if descriptor:
                    name = str(face.get("/BaseFont"))
                    fonts[name] = any(key in descriptor.get_object() for key in ("/FontFile", "/FontFile2", "/FontFile3"))
    assert any(embedded and ("YaHei" in name or "CJK" in name) for name, embedded in fonts.items()), fonts
    assert any(page.get("/Annots") for page in document.pages)
    with pdfium.PdfDocument(pdf) as rendered:
        for index in range(len(pages)):
            rendered[index].render(scale=1.35).to_pil().save(output / f"pdf-page-{index + 1}.png")
    return {"graphics": 5, "pdf_pages": len(pages), "embedded_fonts": fonts}


def input_and_links(exe, output):
    output.mkdir()
    other = output / "下一篇.md"
    other.write_text("# 开头\n\n# 第二章\n\n跨文档定位。\n", encoding="utf-8")
    fixture = output / "入口.md"
    fixture.write_text("[跳到下一篇](下一篇.md#第二章)\n\n第一段中文。\n\n第二段中文。\n\n"
                       "```rust\nlet values = [1, 2, 3]; // " + "very long code " * 10 + "\n```\n", encoding="utf-8")
    child, host, _, preview, log = spawn(exe, output, fixture)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        scale = USER32.GetDpiForWindow(preview) / 96
        coords = lambda x, y: (int(y * scale) << 16) | int(x * scale)
        message(preview, 0x0201, 1, coords(25, 64))
        message(preview, 0x0200, 1, coords(110, 94))
        message(preview, 0x0202, 0, coords(110, 94))
        repaint(preview)
        assert capture(host, output / "多段选区与代码滚动.png")
        image = preview_picture(host, preview, output / "多段选区与代码滚动.png")
        _, track, y = light_code_rail(image, scale)
        at_track = (y << 16) | track
        message(preview, 0x0201, 1, at_track)
        message(preview, 0x0202, 0, at_track)
        wait_until(lambda: event(log, "preview_code_scroll"), child)
        command(host, 128)
        reader = wait_until(lambda: matching_window(child.pid, "WimdAccessiblePreview"), child)
        edit = wait_until(lambda: USER32.FindWindowExW(reader, None, "RICHEDIT50W", None), child)
        buffer = ct.create_unicode_buffer(8192)
        message(edit, 0x000D, len(buffer), ct.addressof(buffer))
        assert "第一段中文" in buffer.value and "第二段中文" in buffer.value
        USER32.PostMessageW(reader, 0x0010, 0, 0)
        assert USER32.IsWindowVisible(host)
        message(preview, 0x0100, 0x09)
        message(preview, 0x0100, 0x0D)
        navigation = wait_until(lambda: event(log, "preview_document_link"), child)
        assert navigation["details"]["line"] == 2
        return {"keyboard_cross_document_fragment": True, "native_reading_snapshot": True}
    finally:
        stop(child, host, output)


def remote_image(exe, output):
    class Endpoint(BaseHTTPRequestHandler):
        def do_GET(self):
            body = SVG.encode()
            self.send_response(200)
            self.send_header("Content-Type", "image/svg+xml")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    output.mkdir()
    with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        fixture = output / "HTTP SVG.md"
        fixture.write_text(f"![远程 SVG](http://127.0.0.1:{server.server_port}/asset)\n", encoding="utf-8")
        child, host, _, _, log = spawn(exe, output, fixture)
        try:
            loaded = wait_until(lambda: event(log, "graphic_resolved"), child, 15)
            assert loaded["details"]["result"] is None, loaded
            wait_until(lambda: event(log, "preview_graphics_drawn"), child)
            return True
        finally:
            stop(child, host, output)
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--with-http", action="store_true", help="also test a loopback HTTP image service")
    args = parser.parse_args()
    exe, output = args.exe.resolve(), args.output.resolve()
    output.mkdir(parents=True)
    evidence = render_and_export(exe, output / "render") | input_and_links(exe, output / "input")
    if args.with_http:
        evidence["extensionless_http_svg"] = remote_image(exe, output / "http")
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
