"""Sample only our visible test panel on the desktop across mouse release."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import time
import sys
from PIL import Image, ImageChops
from round2 import spawn, command, message, event
from round6_editing import set_text
import round21_flicker as screen
from smoke import USER32, wait_until


def run(exe, out):
    out.mkdir()
    doc = out / "find.md"
    doc.write_text("## 语音处理\n\n" + "示例文本 123\n\n" * 40, encoding="utf8")
    child, host, _, _, log = spawn(exe, out, doc)
    try:
        wait_until(lambda: event(log,"preview_first_draw"),child)
        USER32.SetForegroundWindow(host)
        command(host,171)
        panel = wait_until(lambda: USER32.GetDlgItem(host,201), child)
        wait_until(lambda: USER32.IsWindowVisible(panel), child)
        query = USER32.GetDlgItem(host,180)
        set_text(query,"示例文本")
        time.sleep(.45)
        screen.SRCCOPY |= 0x40000000
        def press(dx,dy):
            message(panel,0x201,1,(30<<16)+8)
            message(panel,0x200,1,(((30+dy)&65535)<<16)|((8+dx)&65535))
            time.sleep(.065)
        def release():
            time.sleep(.035)
            message(panel,0x202,0,(30<<16)+8)

        with ThreadPoolExecutor(max_workers=1) as pool:
            total=0
            for i in range(12):
                x,y,w,h=screen.box_of(panel)
                wait_until(lambda: screen.visible_box(host,(x,y,w,h)),child,3)
                dx,dy=(-90,48) if i%2==0 else (90,-48)
                box=(x+dx,y+dy,w,h)
                assert screen.visible_box(host,box)
                press(dx,dy)
                future=pool.submit(release)
                frames=[]
                deadline=time.perf_counter()+.18
                while time.perf_counter()<deadline:
                    frames.append(screen.grab(box))
                    time.sleep(.002)
                future.result()
                assert screen.box_of(panel)==box,(box,screen.box_of(panel))
                def rgb(raw):
                    return Image.frombytes("RGB",(w,h),raw,"raw","BGRX")
                ref=rgb(frames[-1])
                if not i:
                    ref.save(out/"restored.png")
                    rgb(frames[0]).save(out/"moving.png")
                # Count changed pixels compared to the final stable panel, ignoring
                # antialiasing noise and the caret. A missing frame reveals the pane below.
                delta=[sum(ImageChops.difference(rgb(f),ref).convert("L").histogram()[18:]) for f in frames]
                worst=max(delta)
                if worst>w*h*.05:
                    rgb(frames[delta.index(worst)]).save(out/f"outlier-{i}.png")
                print(i,len(frames),worst,round(worst/(w*h),4),flush=True)
                assert len(frames)>=4 and worst<w*h*.05
                total+=len(frames)
            print("PASS release frames",total)
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
