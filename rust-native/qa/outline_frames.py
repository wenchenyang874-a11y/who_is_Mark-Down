"""Exercise the outline chevron on a visible, disposable editor window."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import time
import sys
from PIL import Image, ImageChops
from round2 import spawn, command, message, event
from round3 import TV_STATE, TV_COUNT, tree_children
from round21_flicker import box_of, visible_box, grab
from smoke import USER32, wait_until


def run(exe, out):
    out.mkdir()
    doc = out / "outline.md"
    depth = int(sys.argv[sys.argv.index("--depth")+1]) if "--depth" in sys.argv else (2 if "--nested" in sys.argv else 1)
    assert 1 <= depth <= 5
    nested = depth > 1
    count = 3 if "--short" in sys.argv else 38
    prefix = ["# 第一章 测试文档"] if nested else []
    if nested:
        prefix += ["## 前置章节 " + str(i) for i in range(4)]
        prefix += ["#"*i+" 小节标题 "+str(i) for i in range(2,depth)]
    headings = prefix + ["#"*depth+" 目标标题"] + [
        "#"*(depth+1)+f" 子项 {i:02} 笔记" for i in range(count)]
    headings += [f"## 后续标题 {i:02}" for i in range(30 if nested else 10)]
    doc.write_text("\n\n".join(headings), encoding="utf8")
    child, host, _, _, log = spawn(exe, out, doc)
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        import ctypes as ct
        from ctypes import wintypes as w
        place = ct.WinDLL("user32").SetWindowPos
        place.argtypes = [w.HWND,w.HWND,ct.c_int,ct.c_int,ct.c_int,ct.c_int,w.UINT]
        assert place(host,-1,80,80,1086,734,0x10)
        USER32.SetForegroundWindow(host)
        if "--dark" in sys.argv:
            from round8_appearance import apply, begin, select_theme
            settings = begin(child, host)
            select_theme(settings, 8)
            apply(child, settings, log, close=True)
        command(host, 152)
        tree = USER32.GetDlgItem(host, 156)
        wait_until(lambda: USER32.IsWindowVisible(tree) and message(tree, TV_COUNT) == len(headings), child)
        time.sleep(.25)
        root = tree_children(tree,0)[0]
        height = message(tree, 0x111C)
        scale = USER32.GetDpiForWindow(tree) / 96
        xy = ((height // 2) << 16) | round(15 * scale)
        for level in range(2,depth+1):
            root = tree_children(tree,root)[4 if level==2 else 0]
        offset = len(prefix)*height
        indent = (depth-1)*message(tree,0x1106)
        xy += (offset << 16) + indent
        left, top, width, _ = box_of(tree)
        x = round(32 * scale)+indent
        box = (left+x, top+offset, min(width-x-25, 148), height)
        local="--client" in sys.argv
        if not local:
            wait_until(lambda: visible_box(host, box), child, 5)
        def capture(region):
            if local:
                x0,y0,w0,h0=region
                return grab((x0-left,y0-top,w0,h0),tree)
            return grab(region)
        def sample():
            return Image.frombytes("RGB", box[2:], capture(box), "raw", "BGRX")
        def click():
            message(tree, 513, 1, xy)
            message(tree, 514, 0, xy)
        full=(left,top,width,box_of(tree)[3])
        edge=box_of(USER32.GetDlgItem(host,187))[0]-left
        assert width-30 < edge < width
        def screen():
            return Image.frombytes("RGB",full[2:],capture(full),"raw","BGRX")
        click()
        assert not message(tree, TV_STATE, root, 32) & 32
        time.sleep(.26)
        rail = USER32.GetDlgItem(host,187)
        assert USER32.IsWindowVisible(rail)
        off=screen()
        closed = sample()
        assert len(closed.getcolors(65536) or []) > 12
        closed.save(out / "collapsed.png")
        click()
        assert message(tree, TV_STATE, root, 32) & 32
        time.sleep(.26)
        assert USER32.IsWindowVisible(rail)
        on=screen()
        assert off.crop((edge,0,width,full[3])).tobytes()!=on.crop((edge,0,width,full[3])).tobytes()
        on.save(out/"on.png")
        off.save(out/"off.png")
        opened = sample()
        assert len(opened.getcolors(65536) or []) > 12
        opened.save(out / "expanded.png")
        # Verify that only the arrow moves, including for deep headings.
        band = (left+10,top+offset+height,width-40,min(height*8,box_of(tree)[3]-offset-height))
        print("band",band,box_of(tree),flush=True)
        if not local:
            wait_until(lambda: visible_box(host,band),child,4)
        for direction in ("collapse","expand"):
            frames=[]
            angles=set()
            click()
            until=time.monotonic()+.28
            while time.monotonic()<until:
                current=screen()
                angles.add(current.crop((indent,offset,indent+round(24*scale),offset+height)).tobytes())
                frame=current.crop((10,offset+height,width-30,offset+height+band[3]))
                frames.append(frame)
                time.sleep(.002)
            values=[]
            for frame in frames:
                ink=sum(ImageChops.difference(frame,Image.new("RGB",frame.size,frame.getpixel((0,0)))).convert("L").histogram()[40:])
                values.append(ink)
            print(direction, "glyph frames",len(angles),values,flush=True)
            for index,frame in enumerate(frames):
                frame.save(out/f"{direction}-{index:02}.png")

        if not local:
            assert visible_box(host,full)
        samples=[]
        def exercise():
            for i in range(60):
                click()
                assert bool(message(tree, TV_STATE, root, 32) & 32) == bool(i % 2)
                time.sleep(.04)
        with ThreadPoolExecutor(1) as pool:
            task = pool.submit(exercise)
            total = changed = worst = 0
            while not task.done():
                whole=screen()
                samples.append(whole)
                frame = whole.crop((x,offset,x+box[2],offset+height))
                diff = min(sum(ImageChops.difference(frame, ref).convert("L").histogram()[30:])
                           for ref in (opened, closed))
                total += 1
                changed += diff > 20
                if diff > worst:
                    frame.save(out / "worst.png")
                    worst = diff
                time.sleep(.001)
            task.result()
        assert local or visible_box(host, box)
        print("60 toggles; frames, changed, max changed pixels",total,changed,worst,flush=True)
        if not local:
            for name, region in [
                ("titles",(0,0,edge,offset)),
                ("body",(0,offset+height,edge,full[3])),
                ("rail",(edge,0,width,full[3])),
            ]:
                if not region[3]:
                    continue
                refs=[im.crop(region) for im in (off,on)]
                def delta(frame):
                    return min(sum(ImageChops.difference(frame.crop(region),ref)
                                   .convert("L").histogram()[30:]) for ref in refs)
                errors=list(map(delta,samples))
                print(name, "max unexpected pixels",max(errors),flush=True)
                if max(errors)>20:
                    samples[errors.index(max(errors))].save(out/f"{name}-unexpected.png")
                    off.save(out/"off.png")
                    on.save(out/"on.png")
                    raise AssertionError(name)
        assert total>=40 and not changed
        time.sleep(.25)
        for _ in range(4):
            command(host,153)
            wait_until(lambda: not USER32.IsWindowVisible(tree),child)
            command(host,153)
            wait_until(lambda: USER32.IsWindowVisible(tree) and USER32.IsWindowVisible(rail),child)
            assert message(tree, TV_STATE,root,32) & 32
        assert not event(log,"outline_navigate")
        print("PASS rail and sidebar toggle")
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:3]])
