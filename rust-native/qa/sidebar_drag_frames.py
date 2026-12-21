"""Sample stable row pixels during repeated live sidebar resize, without PrintWindow."""
import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image, ImageChops
from round2 import spawn, message, event
from round8_appearance import item, begin, select_theme, apply
from round2_dialogs import file_dialog
from round10_workspace import close
from round21_flicker import box_of, grab
from smoke import wait_until, USER32


def run(exe, out):
    state = out / "state"
    state.mkdir(parents=True)
    folder = out / "资料"
    folder.mkdir()
    files = [folder / f"笔记 {i:02}.md" for i in range(12)]
    for path in files:
        path.touch()
    files[0].write_text("# 主标题\n\n" + "".join(f"## 章节 {i}\n\n正文\n\n" for i in range(12)), encoding="utf8")
    (state / "recent.json").write_text(json.dumps(list(map(str, files))))
    child, host, _, _, log = spawn(exe, out, files[0])
    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        splitter = item(host, 158)
        if "--dark" in sys.argv:
            settings = begin(child, host)
            select_theme(settings, 8)
            apply(child, settings, log, close=True)
        for tab in (151, 152, 150):
            message(item(host, tab), 245)
            tree = item(host, tab + 4)
            if tab == 150:
                assert USER32.PostMessageW(item(host, 107), 245, 0, 0)
                file_dialog(child, folder, folder=True)
            wait_until(lambda: message(tree, 0x1105) >= 12, child)
            time.sleep(.35)
            height = message(tree, 0x111C) * 7
            width = 130
            def sample():
                data = grab((0, 0, width, height), tree)
                return Image.frombytes("RGB", (width, height), data, "raw", "BGRX")
            ref = sample()
            assert len(ref.getcolors(65536) or []) > 12
            ref.save(out / f"{tab}-reference.png")
            def collect():
                total = changed = 0
                worst = 0
                while not done:
                    frame = sample()
                    total += 1
                    # Buffered alpha blending can round a channel by one.
                    diff = ImageChops.difference(frame, ref)
                    peak = max(hi for _, hi in diff.getextrema())
                    if peak > 3:
                        changed += 1
                        if peak > worst:
                            worst = peak
                            frame.save(out / f"{tab}-worst.png")
                    time.sleep(.002)
                return total, changed, worst
            done = False
            origin = box_of(splitter)[0]
            with ThreadPoolExecutor(1) as pool:
                frames = pool.submit(collect)
                try:
                    message(splitter, 513, 1, 655363)
                    for j in range(240):
                        delta = (10 - abs(j % 20 - 10)) * 17
                        x = origin + delta - box_of(splitter)[0] + 3
                        message(splitter, 512, 1, 655360 + (x & 65535))
                        time.sleep(.006)
                    message(splitter, 514, 0, 655363)
                finally:
                    done = True
            total, changed, worst = frames.result()
            print(tab, total, changed, worst, flush=True)
            assert total >= 30 and not changed
    finally:
        close(child, host, out)


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:3]))
