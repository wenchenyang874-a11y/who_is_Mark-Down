"""Isolated editing, workspace, table and offline export regression."""
import ctypes as ct
from pathlib import Path
import sys
import time
from PIL import Image
from round2 import command, event, message, spawn
from round2_dialogs import file_dialog
from round6_editing import set_text, text
from round12_navigation import shot
from smoke import USER32, matching_window, wait_until


def drop(host, path):
    # WM_DROPFILES transfers a moveable DROPFILES block to the receiving window.
    import struct
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    kernel.GlobalAlloc.restype = ct.c_void_p
    kernel.GlobalLock.argtypes = [ct.c_void_p]
    kernel.GlobalLock.restype = ct.c_void_p
    kernel.GlobalUnlock.argtypes = [ct.c_void_p]
    block = struct.pack("<5I",20,0,0,0,1)+(str(path)+"\0\0").encode("utf-16le")
    handle = kernel.GlobalAlloc(0x42,len(block))
    dest = kernel.GlobalLock(handle)
    assert dest
    ct.memmove(dest,block,len(block))
    kernel.GlobalUnlock(handle)
    assert USER32.PostMessageW(host,0x233,handle,0)


def body(editor):
    return bytes(message(editor, 2007, i) & 255 for i in range(message(editor, 2006)))


def run(exe, out):
    out.mkdir()
    folder = out / "工作区"
    folder.mkdir()
    (folder / "快速打开.md").write_text("quick", encoding="utf8")
    doc = out / "test.md"
    original = b"cat catalog cat cat\r\nnext\r\n\r\n| A | B |\r\n| --- | --- |\r\n| 1 | 2 |\r\n\r\n![alt](img.png)"
    doc.write_bytes(original)
    Image.new("RGB", (12, 12), "red").save(out / "img.png")
    child, host, ed, _, log = spawn(exe, out, doc)
    def item(n):
        return USER32.GetDlgItem(host, n)
    def check(expected):
        wait_until(lambda: text(item(188)) == expected, child, 4)

    try:
        wait_until(lambda: event(log, "preview_first_draw"), child)
        for cmd, prefix in [(843,b"cat catalog cat cat\r\ncat"), (844,b"next"), (846,b"next\r\ncat")]:
            message(ed, 2160, 0, 0)
            message(host, 273, cmd)
            assert body(ed).startswith(prefix), (cmd,body(ed))
            message(ed, 2176)
            assert body(ed) == original
        print("PASS line edits and undo", flush=True)
        message(ed, 2160, 0, 15)
        command(host, 171)
        wait_until(lambda: item(180) and USER32.IsWindowVisible(item(180)), child)
        message(item(210), 0xf5)
        message(item(209), 0xf5)
        set_text(item(180),"cat")
        set_text(item(181),"doggy")
        check("1/2")
        shot(host, out / "options.png")
        message(item(207), 0xf5)
        wait_until(lambda: message(ed,2006) == len(original)+4, child)
        assert body(ed).startswith(b"doggy catalog doggy cat")
        message(ed, 2176)
        check("请重选选区")
        message(item(207),0xf5)
        time.sleep(.25)
        assert body(ed) == original
        message(item(205),0xf5)
        print("PASS word scope and stale replacement",flush=True)
        pos=original.index(b"2 |")
        message(ed,2160,pos,pos)
        USER32.PostMessageW(ed,0x7b,ed,-1)
        wait_until(lambda: matching_window(child.pid,"#32768"),child)
        for key in (0x28,13):
            USER32.PostMessageW(host,0x100,key,1)
        wait_until(lambda: message(ed,2006)>len(original),child)
        assert b"|  |  |\r\n| 1 | 2 |" in body(ed)
        message(ed,2176)
        assert body(ed) == original
        print("PASS source table context and undo",flush=True)
        command(host,842)
        dlg=wait_until(lambda: matching_window(child.pid,"#32770"),child)
        assert text(dlg)=="文档统计"
        USER32.PostMessageW(dlg,0x10,0,0)
        wait_until(lambda: not USER32.IsWindow(dlg),child)
        message(ed,2160,0,0)
        message(ed,0x102,ord("X"),1)
        command(host,841)
        target=out/"out.html"
        file_dialog(child,target)
        wait_until(target.exists,child)
        page=target.read_text(encoding="utf8")
        assert "Xcat" in page and "<table>" in page and "data:image/png;base64," in page
        assert doc.read_bytes()==original
        message(ed,2176)
        print("PASS statistics and HTML with unsaved source + image",flush=True)
        drop(host, folder)
        time.sleep(.65)
        command(host,840)
        dlg=wait_until(lambda: matching_window(child.pid,"#32770"),child)
        query=wait_until(lambda: USER32.GetDlgItem(dlg,10),child)
        set_text(query,"快开")
        wait_until(lambda: message(USER32.GetDlgItem(dlg,11),395)==1,child)
        shot(dlg,out/"quick.png")
        USER32.PostMessageW(query,0x100,13,1)
        wait_until(lambda: message(ed,2006)==5,child)
        assert body(ed)==b"quick"
        print("PASS folder drop and fuzzy open",flush=True)
        message(ed,0x102,ord("X"),1)
        drop(host,doc)
        prompt=wait_until(lambda: matching_window(child.pid,"#32770"),child)
        command(prompt,2)
        wait_until(lambda: not USER32.IsWindow(prompt),child)
        assert body(ed)==b"Xquick"
        message(ed,2176)
        drop(host,doc)
        wait_until(lambda: message(ed,2006)==len(original),child)
        assert body(ed)==original
        print("PASS dropped file, canceled dirty prompt and reopened",flush=True)
    finally:
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=5)


if __name__ == "__main__":
    run(*[Path(p).resolve() for p in sys.argv[1:]])
