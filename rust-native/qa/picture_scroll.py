"""Track an already decoded image across the top edge of the preview."""
from pathlib import Path
import ctypes as ct
from ctypes import wintypes as w
import json
import sys
import time
from PIL import Image
from round2 import event, message, spawn
from round10_workspace import close
from round13_scroll import point
from round21_flicker import box_of, visible_box, grab
from smoke import USER32, wait_until


def run(exe, out):
    out.mkdir()
    green = (24, 167, 98)
    Image.new("RGB", (300, 180), green).save(out / "sample.png")
    blue = (23, 103, 207)
    Image.new("RGB", (300, 180), blue).save(out / "second.png")
    doc = out / "scroll.md"
    doc.write_text("![图](sample.png)\n\n" + "下一段正文。\n\n"*23
                   + "![第二张](second.png)\n\n" + "下一段正文。\n\n"*86, encoding="utf8")
    child, host, editor, preview, log = spawn(exe, out, doc)
    try:
        wait_until(lambda: event(log, "preview_graphics_drawn"), child)
        place = ct.WinDLL("user32").SetWindowPos
        place.argtypes = [w.HWND, w.HWND, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.UINT]
        assert place(host, -1, 80, 80, 1086, 734, 0x10)
        USER32.SetForegroundWindow(host)
        time.sleep(.25)
        rail = USER32.GetDlgItem(host, 186)
        x, y, width, height = box_of(preview)
        box = (x+width//3, y+1, 10, height-2)
        wait_until(lambda: visible_box(host, box), child)
        def bottom():
            im = Image.frombytes("RGB", box[2:], grab(box), "raw", "BGRX")
            return next((j+1 for j in reversed(range(im.height)) if im.getpixel((4,j))==green),0)
        wait_until(lambda: bottom()>100, child)
        def track():
            result = []
            end = time.monotonic()+.28
            while time.monotonic()<end:
                result.append(bottom())
                time.sleep(.003)
            return result
        start = bottom()
        message(rail, 513, 1, point(5,9))
        drag = [start]
        for step in range(1,65):
            message(rail, 512, 1, point(5,9+step))
            if step==2:
                # A queued move without the left button must not hijack a drag.
                message(rail,512,0,point(5,height-1))
            time.sleep(.043)
            drag.append(bottom())
            if drag[-1]==0:
                break
        reverse = [drag[-1]]
        for pos in reversed(range(step)):
            message(rail, 512, 1, point(5,9+pos))
            time.sleep(.043)
            reverse.append(bottom())
        message(rail, 514, 0, point(5,9))
        message(rail, 256, 0x24)
        wait_until(lambda: bottom()==start, child)
        message(editor,2613,2)
        down = [start]+track()
        # The final strip remains in the viewport's top inset.
        assert 0 < down[-1] < 40, down
        message(editor,2613,4)
        down += track()
        message(editor,2613,2)
        up = [down[-1]]+track()
        message(editor,2613,0)
        up += track()
        message(editor, 0x020A, (-120 & 0xffff) << 16)
        wheel = [up[-1]]+track()
        assert message(editor,2152)>0
        if wheel[-1]:
            message(editor, 0x020A, (-120 & 0xffff) << 16)
            wheel += track()
        message(editor, 0x020A, 120 << 16)
        back = [wheel[-1]]+track()
        if message(editor,2152)>0:
            message(editor, 0x020A, 120 << 16)
            back += track()
        assert message(editor,2152)==0
        assert visible_box(host,box)
        results = dict(drag=drag,reverse=reverse,down=down,up=up,wheel=wheel,back=back)
        (out/"positions.json").write_text(json.dumps(results))
        for k,seq in results.items():
            print(k,[v for i,v in enumerate(seq) if i==0 or v!=seq[i-1]],flush=True)
        for seq in (drag,reverse[::-1],down,up[::-1],wheel,back[::-1]):
            assert seq[-1]==0 and seq[0]==start
            assert all(0<=a-b<start*.55 for a,b in zip(seq,seq[1:]))
        assert len(set(drag))>=12 and drag[-2]<20
        # Move by five ordinary rows; only the bottom of the viewport crosses
        # the second picture. Count visible blue pixels in a single column.
        def blue_height():
            im = Image.frombytes("RGB", box[2:], grab(box), "raw", "BGRX")
            return sum(im.getpixel((4,j))==blue for j in range(im.height))
        message(editor,2613,16)
        time.sleep(.3)
        reveal = [blue_height()]
        message(editor,2613,26)
        until = time.monotonic()+.32
        while time.monotonic()<until:
            reveal.append(blue_height())
            time.sleep(.002)
        print("bottom reveal",reveal,flush=True)
        assert reveal[0]==0 and reveal[-1]>40
        assert len(set(reveal))>=3 and reveal==sorted(reveal)
    finally:
        close(child,host,out)


if __name__=="__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
