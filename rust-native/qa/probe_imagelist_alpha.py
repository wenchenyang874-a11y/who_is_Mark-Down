"""Probe how ImageList stores and draws 32-bit images with alpha.

Builds a list image whose centre pixel is half-transparent red and whose other
pixels are fully transparent, draws it onto white, and reports the resulting
pixels for every combination of DIB orientation and draw call.
"""

import ctypes as ct
from ctypes import wintypes as w

user32 = ct.WinDLL("user32", use_last_error=True)
gdi32 = ct.WinDLL("gdi32", use_last_error=True)
comctl = ct.WinDLL("comctl32", use_last_error=True)

HANDLE = ct.c_void_p
HBITMAP = HANDLE
HDC = HANDLE
HGDIOBJ = HANDLE

comctl.ImageList_Create.argtypes = (ct.c_int, ct.c_int, ct.c_uint, ct.c_int, ct.c_int)
comctl.ImageList_Create.restype = HANDLE
comctl.ImageList_Add.argtypes = (HANDLE, HBITMAP, HBITMAP)
comctl.ImageList_Add.restype = ct.c_int
comctl.ImageList_Destroy.argtypes = (HANDLE,)
comctl.ImageList_Destroy.restype = w.BOOL
comctl.ImageList_Draw.argtypes = (HANDLE, ct.c_int, HDC, ct.c_int, ct.c_int, w.UINT)
comctl.ImageList_Draw.restype = w.BOOL
comctl.ImageList_DrawEx.argtypes = (
    HANDLE, ct.c_int, HDC, ct.c_int, ct.c_int, ct.c_int, ct.c_int,
    w.COLORREF, w.COLORREF, w.UINT,
)
comctl.ImageList_DrawEx.restype = w.BOOL

gdi32.CreateDIBSection.argtypes = (HDC, ct.c_void_p, w.UINT, ct.POINTER(ct.c_void_p), HANDLE, w.DWORD)
gdi32.CreateDIBSection.restype = HBITMAP
gdi32.CreateCompatibleDC.argtypes = (HDC,)
gdi32.CreateCompatibleDC.restype = HDC
gdi32.CreateCompatibleBitmap.argtypes = (HDC, ct.c_int, ct.c_int)
gdi32.CreateCompatibleBitmap.restype = HBITMAP
gdi32.SelectObject.argtypes = (HDC, HGDIOBJ)
gdi32.SelectObject.restype = HGDIOBJ
gdi32.DeleteObject.argtypes = (HGDIOBJ,)
gdi32.DeleteObject.restype = w.BOOL
gdi32.DeleteDC.argtypes = (HDC,)
gdi32.DeleteDC.restype = w.BOOL
gdi32.GetDIBits.argtypes = (HDC, HBITMAP, w.UINT, w.UINT, ct.c_void_p, ct.c_void_p, w.UINT)
gdi32.PatBlt.argtypes = (HDC, ct.c_int, ct.c_int, ct.c_int, ct.c_int, w.DWORD)

user32.GetDC.argtypes = (w.HWND,)
user32.GetDC.restype = HDC
user32.ReleaseDC.argtypes = (w.HWND, HDC)

ILC_COLOR32 = 0x20
ILD_TRANSPARENT = 0x1
WHITENESS = 0x00FF0062
DIB_RGB_COLORS = 0
BI_RGB = 0


class BitmapInfoHeader(ct.Structure):
    _fields_ = [
        ("size", w.DWORD), ("width", w.LONG), ("height", w.LONG),
        ("planes", w.WORD), ("bits", w.WORD), ("compression", w.DWORD),
        ("image_size", w.DWORD), ("x", w.LONG), ("y", w.LONG),
        ("used", w.DWORD), ("important", w.DWORD),
    ]


def pattern(size):
    """Glyph-like square: opaque red block in the middle, clear elsewhere."""
    data = bytearray(size * size * 4)
    for y in range(size):
        for x in range(size):
            if size // 4 <= x < size - size // 4 and size // 4 <= y < size - size // 4:
                offset = (y * size + x) * 4
                # Premultiplied opaque red.
                data[offset : offset + 4] = bytes((0, 0, 200, 255))
    return bytes(data)


def run(label, size, top_down, draw):
    screen = user32.GetDC(None)
    target = gdi32.CreateCompatibleDC(screen)
    canvas = gdi32.CreateCompatibleBitmap(screen, size, size)
    previous = gdi32.SelectObject(target, canvas)
    gdi32.PatBlt(target, 0, 0, size, size, WHITENESS)
    handle = comctl.ImageList_Create(size, size, ILC_COLOR32, 3, 0)
    header = BitmapInfoHeader(
        ct.sizeof(BitmapInfoHeader), size, -size if top_down else size, 1, 32,
        BI_RGB, 0, 0, 0, 0, 0,
    )
    bits = ct.c_void_p()
    bitmap = gdi32.CreateDIBSection(screen, ct.byref(header), DIB_RGB_COLORS, ct.byref(bits), None, 0)
    assert bitmap, ct.get_last_error()
    data = pattern(size)
    ct.memmove(bits, data, len(data))
    index = comctl.ImageList_Add(handle, bitmap, None)
    gdi32.DeleteObject(bitmap)
    draw(handle, target)
    info = BitmapInfoHeader(ct.sizeof(BitmapInfoHeader), size, -size, 1, 32, BI_RGB, 0, 0, 0, 0, 0)
    buffer = ct.create_string_buffer(size * size * 4)
    assert gdi32.GetDIBits(target, canvas, 0, size, buffer, ct.byref(info), 0) == size
    pixels = buffer.raw
    corner = tuple(pixels[0:4])
    centre_offset = ((size // 2) * size + size // 2) * 4
    centre = tuple(pixels[centre_offset : centre_offset + 4])
    print(f"{label}: add={index} corner(BGR)={corner} centre(BGR)={centre}")
    gdi32.SelectObject(target, previous)
    comctl.ImageList_Destroy(handle)
    gdi32.DeleteObject(canvas)
    gdi32.DeleteDC(target)
    user32.ReleaseDC(None, screen)


if __name__ == "__main__":
    for size in (4, 19):
        for top_down in (True, False):
            run(
                f"size={size} top_down={top_down} Draw",
                size,
                top_down,
                lambda handle, dc: comctl.ImageList_Draw(handle, 0, dc, 0, 0, ILD_TRANSPARENT),
            )
            run(
                f"size={size} top_down={top_down} DrawEx",
                size,
                top_down,
                lambda handle, dc: comctl.ImageList_DrawEx(
                    handle, 0, dc, 0, 0, 0, 0, 0xFFFFFFFF, 0xFFFFFFFF, ILD_TRANSPARENT
                ),
            )
