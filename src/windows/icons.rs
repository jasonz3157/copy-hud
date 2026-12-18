use super::{instance, render::Screen};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP},
        UI::{
            HiDpi::*,
            Shell::{ExtractIconExW, SHDefExtractIconW},
            WindowsAndMessaging::*,
        },
    },
};

// Own only private, copied or extracted handles. Never destroy a class icon or
// a handle borrowed via WM_GETICON.
pub struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DestroyIcon(self.handle());
            }
        }
    }
}

impl Default for Icon {
    fn default() -> Self {
        Self::resource(256)
    }
}

impl Icon {
    pub fn handle(&self) -> HICON {
        self.0
    }

    pub fn resource(size: i32) -> Self {
        // LR_SHARED may return the first cached size for this resource ID.
        Self(unsafe {
            LoadImageW(
                instance(),
                101 as *const u16,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        })
    }

    fn width(&self) -> i32 {
        unsafe {
            let mut info = ICONINFO::default();
            if GetIconInfo(self.handle(), &mut info) == 0 {
                return 0;
            }
            let mut bitmap = BITMAP::default();
            let handle = if info.hbmColor.is_null() {
                info.hbmMask
            } else {
                info.hbmColor
            };
            GetObjectW(
                handle,
                size_of::<BITMAP>() as i32,
                (&mut bitmap as *mut BITMAP).cast(),
            );
            for h in [info.hbmColor, info.hbmMask] {
                if !h.is_null() {
                    DeleteObject(h);
                }
            }
            bitmap.bmWidth
        }
    }

    pub unsafe fn source(owner: HWND, path: &[u16], screen: Screen) -> Self {
        let mut window = Self(null_mut());
        if !owner.is_null() {
            let mut handle = 0;
            SendMessageTimeoutW(
                owner,
                WM_GETICON,
                ICON_BIG as usize,
                screen.dpi as isize,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                &mut handle,
            );
            if handle == 0 {
                handle = GetClassLongPtrW(owner, GCLP_HICON);
            }
            if handle != 0 {
                window = Self(CopyIcon(handle as HICON));
                if window.width() >= screen.icon_size() {
                    return window;
                }
            }
        }
        // Request the large executable resource explicitly. ExtractIconEx alone
        // often returns 32px, too small for the 52px preview at 200%.
        if !path.is_empty() {
            let mut handle = null_mut();
            SHDefExtractIconW(path.as_ptr(), 0, 0, &mut handle, null_mut(), 256);
            if handle.is_null() && window.0.is_null() {
                ExtractIconExW(path.as_ptr(), 0, &mut handle, null_mut(), 1);
            }
            if !handle.is_null() {
                return Self(handle);
            }
        }
        if window.0.is_null() {
            Self::default()
        } else {
            window
        }
    }
}

fn tray_size(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(1)
}

pub fn tray() -> Icon {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), null());
        let dpi = GetDpiForWindow(taskbar);
        Icon::resource(tray_size(if dpi == 0 { GetDpiForSystem() } else { dpi }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_tray_sizes_are_not_shared() {
        for (dpi, px) in [
            (96, 16),
            (120, 20),
            (144, 24),
            (192, 32),
            (240, 40),
            (96, 16),
        ] {
            assert_eq!(tray_size(dpi), px);
            assert_eq!(Icon::resource(tray_size(dpi)).width(), px);
        }
        assert_eq!(Icon::default().width(), 256);
    }
}
