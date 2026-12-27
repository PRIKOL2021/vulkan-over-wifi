"""An empty 720p display surface for the existing Rust receiver, no game input."""
import ctypes as c
from ctypes import wintypes as w
import os
import sys
import threading
import time


class WindowClass(c.Structure):
    _fields_ = [
        ("style", w.UINT), ("proc", c.c_void_p), ("class_extra", c.c_int),
        ("window_extra", c.c_int), ("instance", w.HINSTANCE), ("icon", w.HANDLE),
        ("cursor", w.HANDLE), ("brush", w.HANDLE), ("menu", w.LPCWSTR), ("name", w.LPCWSTR)
    ]


def main():
    user = c.windll.user32
    user.SetProcessDPIAware()
    gdi, kernel = c.windll.gdi32, c.windll.kernel32
    kernel.GetModuleHandleW.restype = w.HINSTANCE
    user.LoadCursorW.argtypes = [w.HINSTANCE, c.c_void_p]
    user.LoadCursorW.restype = gdi.GetStockObject.restype = w.HANDLE
    user.RegisterClassW.argtypes = [c.POINTER(WindowClass)]
    user.UnregisterClassW.argtypes = [w.LPCWSTR, w.HINSTANCE]
    user.CreateWindowExW.argtypes = [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD,
                                    c.c_int,c.c_int,c.c_int,c.c_int,w.HWND,w.HANDLE,w.HINSTANCE,c.c_void_p]
    user.CreateWindowExW.restype = w.HWND
    user.ShowWindow.argtypes = [w.HWND, c.c_int]
    user.SetWindowPos.argtypes = [w.HWND,w.HWND,c.c_int,c.c_int,c.c_int,c.c_int,w.UINT]
    user.SetLayeredWindowAttributes.argtypes = [w.HWND,w.DWORD,w.BYTE,w.DWORD]
    user.UpdateWindow.argtypes = user.DestroyWindow.argtypes = user.IsWindow.argtypes = [w.HWND]
    user.IsIconic.argtypes = user.IsWindowVisible.argtypes = [w.HWND]
    user.GetClientRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
    user.GetDC.argtypes = [w.HWND]
    user.GetDC.restype = w.HDC
    user.ReleaseDC.argtypes = [w.HWND, w.HDC]
    gdi.GetClipBox.argtypes = [w.HDC, c.POINTER(w.RECT)]
    # Rust blits to the top-level HWND. A toolkit with a covering child
    # window can make StretchDIBits report success on an EMPTY clip region.
    # Use one native window, deliberately without child controls.
    name = "OpenArenaV100Display"
    instance = kernel.GetModuleHandleW(None)
    cls = WindowClass(0, c.cast(user.DefWindowProcW, c.c_void_p), 0, 0, instance, None,
                      user.LoadCursorW(None, 32512), gdi.GetStockObject(4), None, name)
    if not user.RegisterClassW(c.byref(cls)):
        raise c.WinError()
    style = 0x00CA0000  # caption, system menu, minimize
    bounds = w.RECT(0,0,1280,720)
    work = w.RECT()
    if not user.AdjustWindowRect(c.byref(bounds),style,False) or not user.SystemParametersInfoW(48,0,c.byref(work),0):
        raise c.WinError()
    width, height = bounds.right-bounds.left, bounds.bottom-bounds.top
    x = max(work.left,(work.left+work.right-width)//2)
    y = max(work.top,(work.top+work.bottom-height)//2)
    # WS_EX_LAYERED and LWA_ALPHA at full opacity give GDI its own
    # 1280x720 backing surface even when dragged across a monitor edge.
    hwnd = user.CreateWindowExW(0x00080000,name,"OpenArena   •   " + sys.argv[1],style,x,y,width,height,None,None,instance,None)
    if not hwnd:
        raise c.WinError()
    if not user.SetLayeredWindowAttributes(hwnd,0,255,2):
        raise c.WinError()
    user.ShowWindow(hwnd, 4)
    # Keep the display mapped at full resolution, below the user's work.
    # No topmost flag, focus changes or controls outside this process.
    if not user.SetWindowPos(hwnd,1,0,0,0,0,0x0013):
        raise c.WinError()
    user.UpdateWindow(hwnd)
    dwm = c.windll.dwmapi.DwmGetWindowAttribute
    dwm.argtypes = [w.HWND, w.DWORD, c.c_void_p, w.DWORD]
    stop = threading.Event()

    def control():
        # Also safe if the user closes the window before the parent ends
        # the stream. No buffered-reader lock survives in a daemon thread.
        os.read(sys.stdin.fileno(),1)
        stop.set()

    threading.Thread(target=control, daemon=True).start()
    checks = 0

    def drawable():
        cloaked = w.DWORD()
        rect = w.RECT()
        if not user.IsWindowVisible(hwnd):
            return "closed"
        if user.IsIconic(hwnd):
            return "minimized"
        if dwm(hwnd, 14, c.byref(cloaked), c.sizeof(cloaked)) or cloaked.value:
            return "cloaked"
        if not user.GetClientRect(hwnd,c.byref(rect)) or (rect.right, rect.bottom) != (1280,720):
            return f"resized to {rect.right}x{rect.bottom}"
        dc = user.GetDC(hwnd)
        if not dc:
            return "missing DC"
        try:
            clip = w.RECT()
            region = gdi.GetClipBox(dc, c.byref(clip))
            bounds = clip.left,clip.top,clip.right,clip.bottom
            if region != 2 or bounds != (0,0,1280,720):
                return f"clip region {region} {bounds}"
        finally:
            user.ReleaseDC(hwnd,dc)

    msg = w.MSG()
    next_check = time.monotonic() + .2
    try:
        while not stop.is_set():
            while user.PeekMessageW(c.byref(msg), None, 0, 0, 1):
                user.TranslateMessage(c.byref(msg))
                user.DispatchMessageW(c.byref(msg))
            if time.monotonic() >= next_check:
                reason = drawable()
                if reason:
                    print("HIDDEN", reason, file=sys.stderr, flush=True)
                    return
                checks += 1
                if checks == 1:
                    print("READY", flush=True)
                next_check = time.monotonic() + .2
            user.MsgWaitForMultipleObjectsEx(0,None,40,0x04FF,4)
        print("DONE", checks, flush=True)
    finally:
        if user.IsWindow(hwnd):
            user.DestroyWindow(hwnd)
        user.UnregisterClassW(name, instance)


if __name__ == "__main__":
    main()
