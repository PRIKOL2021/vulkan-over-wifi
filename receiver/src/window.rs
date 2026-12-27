//! Windows presentation to this session's game only. No window hooks or input APIs.
use crate::frame::Size;
use std::{io, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Graphics::Gdi::{
        GdiFlush, GetDC, ReleaseDC, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, SRCCOPY,
    },
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    UI::{
        HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{
            EnumWindows, GetClientRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        },
    },
};

pub struct Game(HANDLE);

impl Game {
    pub fn open(pid: u32) -> io::Result<Self> {
        // Request only the right to wait for termination.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    pub fn running(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.0, 0) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub struct Window {
    pid: u32,
    hwnd: HWND,
}

fn dimensions(hwnd: HWND, pid: u32, size: Size) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut owner = 0;
    let mut rect = RECT::default();
    // A cached HWND may have been destroyed and recycled since the last frame.
    unsafe {
        if GetWindowThreadProcessId(hwnd, &mut owner) == 0
            || owner != pid
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetClientRect(hwnd, &mut rect) == 0
        {
            return None;
        }
    }
    size.accepts(rect.right, rect.bottom)
        .then_some((rect.right, rect.bottom))
}

struct Search {
    pid: u32,
    size: Size,
    found: HWND,
}
unsafe extern "system" fn find(hwnd: HWND, arg: LPARAM) -> i32 {
    // EnumWindows calls synchronously while the stack value in blit is alive.
    let target = &mut *(arg as *mut Search);
    if dimensions(hwnd, target.pid, target.size).is_some() {
        target.found = hwnd;
        return 0;
    }
    1
}

impl Window {
    pub fn new(pid: u32) -> Self {
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        Self {
            pid,
            hwnd: null_mut(),
        }
    }

    pub fn blit(&mut self, size: Size, pixels: &[u8]) -> bool {
        if pixels.len() != size.bytes() {
            return false;
        }
        let dest = dimensions(self.hwnd, self.pid, size).or_else(|| {
            let mut query = Search {
                pid: self.pid,
                size,
                found: null_mut(),
            };
            unsafe {
                EnumWindows(Some(find), (&mut query as *mut Search) as LPARAM);
            }
            self.hwnd = query.found;
            dimensions(self.hwnd, self.pid, size)
        });
        let Some((dw, dh)) = dest else {
            return false;
        };
        let (w, h) = (size.w as i32, size.h as i32);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: pixels.len() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        // BGRA, top down, 32 bpp. Pixels and header remain valid until GDI flush.
        unsafe {
            let dc = GetDC(self.hwnd);
            if dc.is_null() {
                return false;
            }
            let n = StretchDIBits(
                dc,
                0,
                0,
                dw,
                dh,
                0,
                0,
                w,
                h,
                pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            let flushed = GdiFlush() != 0;
            ReleaseDC(self.hwnd, dc);
            flushed && n != -1 && [h as u32, dh as u32].contains(&n.unsigned_abs())
        }
    }
}
