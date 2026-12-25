// The listener sends only change notifications. Delayed rendering, decoding and
// icon lookup run here so a busy clipboard owner cannot stall the tray or HUD.
use super::{icons::Icon, Request};
use crate::{
    model::{single_line, PreviewPolicy},
    picture::{self, Picture},
};
use std::{ptr::null_mut, slice, thread, time::Duration};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, Memory::*, Ole::*, Threading::*},
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
};

pub enum Content {
    Text(String),
    Image(Picture),
}

pub struct Preview {
    pub content: Content,
    pub icon: Option<Icon>,
}

unsafe fn process_path(owner: HWND) -> Vec<u16> {
    let mut pid = 0;
    if owner.is_null() || GetWindowThreadProcessId(owner, &mut pid) == 0 {
        return vec![];
    }
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
        return vec![];
    }
    let mut path = vec![0; 32768];
    let mut size = path.len() as u32;
    let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size);
    CloseHandle(process);
    if ok == 0 {
        return vec![];
    }
    path.truncate(size as usize);
    path.push(0);
    path
}

struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

impl Open {
    unsafe fn acquire() -> Option<Self> {
        for delay in [0, 5, 10, 20, 40, 80] {
            if delay != 0 {
                thread::sleep(Duration::from_millis(delay));
            }
            if OpenClipboard(null_mut()) != 0 {
                return Some(Self);
            }
        }
        None
    }

    // Callback cannot keep a borrowed pointer after GlobalUnlock/CloseClipboard.
    unsafe fn read<T>(&self, format: u32, parse: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        if format == 0 || IsClipboardFormatAvailable(format) == 0 {
            return None;
        }
        let mem = GetClipboardData(format);
        if mem.is_null() {
            return None;
        }
        let size = GlobalSize(mem);
        if size == 0 || size > isize::MAX as usize {
            return None;
        }
        let data = GlobalLock(mem);
        if data.is_null() {
            return None;
        }
        let result = parse(slice::from_raw_parts(data.cast(), size));
        GlobalUnlock(mem);
        result
    }

    unsafe fn text(&self, policy: PreviewPolicy) -> Option<Content> {
        if policy == PreviewPolicy::ImageOnly {
            return None;
        }
        self.read(CF_UNICODETEXT as u32, |bytes| {
            // GlobalLock returns aligned memory. Only inspect the bounded prefix.
            let units =
                slice::from_raw_parts(bytes.as_ptr().cast::<u16>(), (bytes.len() / 2).min(4096));
            single_line(units).map(Content::Text)
        })
    }

    unsafe fn content(self, bounds: (usize, usize), policy: PreviewPolicy) -> Option<Content> {
        // IsClipboardFormatAvailable also reports formats Windows can synthesize.
        // Enumeration puts the publisher's formats before their conversions.
        if IsClipboardFormatAvailable(CF_DIB as u32) != 0
            || IsClipboardFormatAvailable(CF_DIBV5 as u32) != 0
        {
            let mut current = 0;
            let formats = std::iter::from_fn(|| {
                current = EnumClipboardFormats(current);
                (current != 0).then_some(current)
            });
            for format in bitmap_order(formats) {
                if let Some(img) = self.read(format as u32, |bytes| picture::dib(bytes, bounds)) {
                    return Some(Content::Image(img));
                }
            }
        }

        let encoded = [w!("PNG"), w!("image/png")].into_iter().find_map(|format| {
            self.read(RegisterClipboardFormatW(format), |bytes| {
                (bytes.len() <= 32 * 1024 * 1024).then(|| bytes.to_vec())
            })
        });
        let Some(encoded) = encoded else {
            return self.text(policy);
        };
        let sequence = GetClipboardSequenceNumber();
        drop(self);
        if let Some(img) = picture::png(&encoded, bounds) {
            return Some(Content::Image(img));
        }
        // Don't make the owner render a second, potentially delayed format
        // unless decoding failed. Never fall back to text from a newer copy.
        if sequence == 0 || policy == PreviewPolicy::ImageOnly {
            return None;
        }
        let clip = Self::acquire()?;
        if sequence != GetClipboardSequenceNumber() {
            return None;
        }
        clip.text(policy)
    }
}

fn bitmap_order(mut formats: impl Iterator<Item = u32>) -> [u16; 2] {
    let first = formats.find(|&fmt| fmt == CF_DIB as u32 || fmt == CF_DIBV5 as u32);
    if first == Some(CF_DIB as u32) {
        [CF_DIB, CF_DIBV5]
    } else {
        [CF_DIBV5, CF_DIB]
    }
}

pub fn capture(request: &Request) -> Option<Preview> {
    unsafe {
        let clip = Open::acquire()?;
        let owner = GetClipboardOwner();
        let path = process_path(owner);
        // WinShun marks a fresh capture with WinShun.ImageOrigin. Its
        // ClipboardEntry mark also appears on fresh captures, so filtering by
        // ClipboardEntry alone would suppress both. Inspect format presence
        // only, on the same open clipboard as the owner and the image.
        let origin = request.settings.winshun_screenshots_only && {
            let format = RegisterClipboardFormatW(w!("WinShun.ImageOrigin"));
            format != 0 && IsClipboardFormatAvailable(format) != 0
        };
        let owner_path = path.strip_suffix(&[0]).map(String::from_utf16_lossy);
        let policy = request
            .settings
            .preview_policy(owner_path.as_deref(), origin);
        if policy == PreviewPolicy::Skip {
            return None;
        }
        for flag in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("Clipboard Viewer Ignore"),
        ] {
            let format = RegisterClipboardFormatW(flag);
            if format != 0 && IsClipboardFormatAvailable(format) != 0 {
                return None;
            }
        }

        let content = clip.content(request.screen.image_bounds(), policy)?;
        Some(Preview {
            content,
            icon: request
                .screen
                .show_source_icon
                .then(|| Icon::source(owner, &path, request.screen)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_first_advertised_bitmap_over_synthesized_alternatives() {
        let dib = CF_DIB as u32;
        let v5 = CF_DIBV5 as u32;
        let shun = [0xc001, 0xc002, dib, v5, 0xc003, 0xc004];
        assert_eq!(bitmap_order(shun.into_iter()), [CF_DIB, CF_DIBV5]);
        assert_eq!(bitmap_order([v5, dib].into_iter()), [CF_DIBV5, CF_DIB]);
        assert_eq!(bitmap_order(std::iter::empty()), [CF_DIBV5, CF_DIB]);
    }
}
