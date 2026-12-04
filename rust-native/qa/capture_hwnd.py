"""Capture an explicitly validated probe window with no desktop crop."""
import ctypes
from ctypes import wintypes as w

from PIL import Image

user = ctypes.WinDLL("user32", use_last_error=True)
gdi = ctypes.WinDLL("gdi32", use_last_error=True)

user.PrintWindow.argtypes = (w.HWND, w.HDC, w.UINT)
user.GetDC.argtypes = (w.HWND,)
user.GetDC.restype = w.HDC
user.ReleaseDC.argtypes = (w.HWND, w.HDC)
user.GetWindowRect.argtypes = (w.HWND, ctypes.POINTER(w.RECT))
gdi.CreateCompatibleDC.argtypes = (w.HDC,)
gdi.CreateCompatibleDC.restype = w.HDC
gdi.CreateCompatibleBitmap.argtypes = (w.HDC, ctypes.c_int, ctypes.c_int)
gdi.CreateCompatibleBitmap.restype = w.HBITMAP
gdi.SelectObject.argtypes = (w.HDC, w.HGDIOBJ)
gdi.SelectObject.restype = w.HGDIOBJ
gdi.DeleteObject.argtypes = (w.HGDIOBJ,)
gdi.DeleteDC.argtypes = (w.HDC,)
gdi.GetDIBits.argtypes = (w.HDC, w.HBITMAP, w.UINT, w.UINT, ctypes.c_void_p, ctypes.c_void_p, w.UINT)


class BitmapInfo(ctypes.Structure):
    _fields_ = [
        ("size", w.DWORD), ("width", w.LONG), ("height", w.LONG),
        ("planes", w.WORD), ("bits", w.WORD), ("compression", w.DWORD),
        ("image_size", w.DWORD), ("x_resolution", w.LONG), ("y_resolution", w.LONG),
        ("colors_used", w.DWORD), ("colors_important", w.DWORD),
    ]


def capture(window, destination):
    rectangle = w.RECT()
    if not user.GetWindowRect(window, ctypes.byref(rectangle)):
        return False
    width, height = rectangle.right - rectangle.left, rectangle.bottom - rectangle.top
    if not (1 <= width <= 4096 and 1 <= height <= 2160):
        return False
    dc = user.GetDC(window)
    if not dc:
        return False
    target = gdi.CreateCompatibleDC(dc)
    bitmap = gdi.CreateCompatibleBitmap(dc, width, height)
    try:
        if not target or not bitmap:
            return False
        previous = gdi.SelectObject(target, bitmap)
        try:
            if not user.PrintWindow(window, target, 2):
                return False
        finally:
            gdi.SelectObject(target, previous)
        info = BitmapInfo(ctypes.sizeof(BitmapInfo), width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
        pixels = ctypes.create_string_buffer(width * height * 4)
        if gdi.GetDIBits(target, bitmap, 0, height, pixels, ctypes.byref(info), 0) != height:
            return False
        image = Image.frombytes("RGB", (width, height), pixels.raw, "raw", "BGRX")
        if max(high - low for low, high in image.getextrema()) < 10:
            return False
        image.save(destination)
        return True
    finally:
        if bitmap:
            gdi.DeleteObject(bitmap)
        if target:
            gdi.DeleteDC(target)
        user.ReleaseDC(window, dc)
