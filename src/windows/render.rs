mod native;
pub(super) use native::Renderer;

// A 32-bit premultiplied DIB lets the whole window be click-through while
// keeping antialiased corners and a per-pixel shadow.
use super::{
    clipboard::{Content, Preview},
    settings,
};
use crate::{
    model::{fit_text, Transparency},
    picture::Picture,
};
use std::{mem::size_of, ptr::null_mut, slice};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

// WinUI Body uses 14 device-independent pixels at normal weight.
const BODY_DIP: i32 = 14;

#[derive(Clone, Copy)]
pub struct Screen {
    work: RECT,
    pub(super) dpi: u32,
    max_width: i32,
    pub(super) show_source_icon: bool,
}

impl Screen {
    pub fn active(width: u32, show_source_icon: bool) -> Option<Self> {
        unsafe {
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut x, mut y) = (96, 96);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) != 0 {
                x = 96;
            }
            let mut screen = Self {
                work: info.rcWork,
                dpi: x.clamp(72, 480),
                max_width: 0,
                show_source_icon,
            };
            screen.max_width = screen
                .px(width as i32)
                .min(info.rcWork.right - info.rcWork.left - screen.px(32));
            (screen.max_width >= screen.px(100)).then_some(screen)
        }
    }

    fn px(&self, logical: i32) -> i32 {
        (logical * self.dpi as i32 + 48) / 96
    }

    pub(super) fn icon_size(&self) -> i32 {
        self.px(26)
    }

    // Use the same inset for text measurement, thumbnail sampling and painting.
    fn icon_space(&self) -> i32 {
        if self.show_source_icon {
            self.icon_size() + self.px(12)
        } else {
            0
        }
    }

    fn available(&self) -> i32 {
        self.max_width - 2 * self.px(16) - self.icon_space()
    }

    pub fn image_bounds(&self) -> (usize, usize) {
        (
            self.available().min(self.px(176)) as usize,
            self.px(96) as usize,
        )
    }
}

type Pixel = [u8; 4];

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    data: *mut Pixel,
    width: i32,
    height: i32,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl Surface {
    fn new(width: i32, height: i32) -> Option<Self> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous,
                data: bits.cast(),
                width,
                height,
            })
        }
    }

    fn pixels(&mut self) -> &mut [Pixel] {
        unsafe {
            GdiFlush();
            slice::from_raw_parts_mut(self.data, (self.width * self.height) as usize)
        }
    }

    fn place(&mut self, x: i32, y: i32, image: &Picture) {
        let stride = self.width as usize;
        let dest = self.pixels();
        for (row, src) in image.pixels.chunks_exact(image.width).enumerate() {
            let start = (y as usize + row) * stride + x as usize;
            for (d, &s) in dest[start..].iter_mut().zip(src) {
                over(d, s);
            }
        }
    }
}

fn over(dst: &mut Pixel, src: Pixel) {
    for i in 0..4 {
        dst[i] = src[i].saturating_add(((dst[i] as u16 * (255 - src[3]) as u16 + 127) / 255) as u8);
    }
}

fn tint(color: Pixel, amount: f32) -> Pixel {
    let a = amount.clamp(0., 1.) * color[3] as f32 / 255.;
    [
        (color[0] as f32 * a).round() as u8,
        (color[1] as f32 * a).round() as u8,
        (color[2] as f32 * a).round() as u8,
        (a * 255.).round() as u8,
    ]
}

// ClearType resolves each color channel against the actual opaque background.
// The panel, Direct2D target and GDI fallback use the same BGRA values.
fn background(dark: bool) -> Pixel {
    if dark {
        [43, 39, 36, 255]
    } else {
        [255, 248, 245, 255]
    }
}

fn foreground(dark: bool) -> Pixel {
    if dark {
        [255; 4]
    } else {
        [26, 26, 26, 255]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Smoothing {
    ClearType,
    Grayscale,
    Aliased,
}

impl Smoothing {
    fn current() -> Self {
        let query = |action| {
            let mut value = 0u32;
            let ok =
                unsafe { SystemParametersInfoW(action, 0, (&mut value as *mut u32).cast(), 0) };
            (ok != 0).then_some(value)
        };
        match (query(SPI_GETFONTSMOOTHING), query(SPI_GETFONTSMOOTHINGTYPE)) {
            (Some(0), _) => Self::Aliased,
            (Some(_), Some(FE_FONTSMOOTHINGCLEARTYPE)) => Self::ClearType,
            _ => Self::Grayscale,
        }
    }
}

// Signed distance to a rounded rectangle centered at the origin.
fn distance(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let dx = x.abs() - w / 2. + r;
    let dy = y.abs() - h / 2. + r;
    dx.max(dy).min(0.) + (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt() - r
}

fn panel(surface: &mut Surface, screen: Screen, dark: bool) {
    let margin = screen.px(12);
    let (w, h) = (surface.width - 2 * margin, surface.height - 2 * margin);
    let (sw, sh) = (surface.width, surface.height);
    let radius = screen.px(12) as f32;
    let sigma = screen.px(5) as f32;
    let base = background(dark);
    let border = if dark {
        [255, 255, 255, 44]
    } else {
        [255, 255, 255, 180]
    };
    let pixels = surface.pixels();
    for y in 0..sh {
        let cy = (2 * y + 1 - sh) as f32 / 2.;
        for x in 0..sw {
            let cx = (2 * x + 1 - sw) as f32 / 2.;
            let d = distance(cx, cy, w as f32, h as f32, radius);
            let s = distance(cx, cy - sigma * 0.6, w as f32, h as f32, radius).max(0.);
            let mut p = [0, 0, 0, (46. * (-0.5 * (s / sigma).powi(2)).exp()) as u8];
            over(&mut p, tint(base, 0.5 - d));
            over(&mut p, tint(border, 1. - (d + 0.5).abs()));
            pixels[(y * sw + x) as usize] = p;
        }
    }
}

fn round_thumbnail(image: &mut Picture, screen: Screen) {
    let (w, h) = (image.width as f32, image.height as f32);
    let radius = (screen.px(6) as f32).min(w.min(h) / 2.);
    for (i, p) in image.pixels.iter_mut().enumerate() {
        let x = (i % image.width) as f32 + 0.5 - w / 2.;
        let y = (i / image.width) as f32 + 0.5 - h / 2.;
        let cover = (0.5 - distance(x, y, w, h, radius)).clamp(0., 1.);
        *p = p.map(|c| (c as f32 * cover).round() as u8);
    }
}

fn gdi_icon(icon: HICON, size: i32) -> Option<Picture> {
    // Composite on black and white to recover alpha even for legacy AND/XOR icons.
    let mut surface = Surface::new(size, size)?;
    let mut draw = |bg| {
        surface.pixels().fill([bg, bg, bg, 255]);
        unsafe {
            DrawIconEx(surface.dc, 0, 0, icon, size, size, 0, null_mut(), DI_NORMAL);
        }
        surface.pixels().to_vec()
    };
    let mut pixels = draw(0);
    for (black, white) in pixels.iter_mut().zip(draw(255)) {
        black[3] = 255 - white[1].saturating_sub(black[1]);
    }
    Some(Picture {
        width: size as usize,
        height: size as usize,
        pixels,
    })
}

fn gdi_text(renderer: &Renderer, text: &str, screen: Screen, smoothing: Smoothing) -> Option<Body> {
    // Keep RGB subpixels in the fallback too. COLORREF byte order is RGB.
    fn color([b, g, r, _]: Pixel) -> u32 {
        u32::from_le_bytes([r, g, b, 0])
    }
    let limit = screen.available();
    let h = screen.px(34);
    let mut surface = Surface::new(limit, h)?;
    unsafe {
        let font = CreateFontW(
            -screen.px(BODY_DIP),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            match smoothing {
                Smoothing::ClearType => CLEARTYPE_QUALITY,
                Smoothing::Grayscale => ANTIALIASED_QUALITY,
                Smoothing::Aliased => NONANTIALIASED_QUALITY,
            } as u32,
            DEFAULT_PITCH as u32,
            renderer.gdi_family(text).unwrap_or_else(|| {
                if text.is_ascii() {
                    w!("Segoe UI")
                } else {
                    w!("Microsoft YaHei UI")
                }
            }),
        );
        if font.is_null() {
            return None;
        }
        let previous = SelectObject(surface.dc, font);
        SetBkMode(surface.dc, OPAQUE as i32);
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER;
        let measure = |line: &str| {
            let utf16: Vec<_> = line.encode_utf16().collect();
            let mut rect = RECT::default();
            DrawTextW(
                surface.dc,
                utf16.as_ptr(),
                utf16.len() as i32,
                &mut rect,
                flags | DT_CALCRECT,
            );
            rect.right
        };
        let fitted = fit_text(text, limit, measure);
        let width = measure(&fitted).min(limit);
        let units: Vec<_> = fitted.encode_utf16().collect();
        let mut draw = |dark| {
            if width <= 0 {
                return None;
            }
            surface.pixels().fill(background(dark));
            SetBkColor(surface.dc, color(background(dark)));
            SetTextColor(surface.dc, color(foreground(dark)));
            let mut rect = RECT {
                right: width,
                bottom: h,
                ..Default::default()
            };
            if DrawTextW(
                surface.dc,
                units.as_ptr(),
                units.len() as i32,
                &mut rect,
                flags,
            ) == 0
            {
                return None;
            }
            let pixels = surface
                .pixels()
                .chunks_exact(limit as usize)
                .flat_map(|row| row[..width as usize].iter())
                .map(|p| [p[0], p[1], p[2], 255])
                .collect();
            Some(Picture {
                width: width as usize,
                height: h as usize,
                pixels,
            })
        };
        let pair = draw(false).zip(draw(true));
        SelectObject(surface.dc, previous);
        DeleteObject(font);
        pair.map(|(light, dark)| Body::Text { light, dark })
    }
}

// Only finished bitmaps cross the thread boundary. A theme change can swap
// the text immediately without retaining the string or reopening the clipboard.
enum Body {
    Text { light: Picture, dark: Picture },
    Image(Picture),
}

impl Body {
    fn picture(&self, dark_theme: bool) -> &Picture {
        match self {
            Self::Text { light, dark } => {
                if dark_theme {
                    dark
                } else {
                    light
                }
            }
            Self::Image(image) => image,
        }
    }
}

pub struct Layers {
    icon: Option<Picture>,
    body: Body,
}

impl Layers {
    pub(super) fn is_image(&self) -> bool {
        matches!(self.body, Body::Image(_))
    }
}

impl Renderer {
    pub fn warm_up(&self) {
        if let Some(screen) = Screen::active(120, true) {
            let _ = self.text("Aa", screen, Smoothing::current());
        }
    }

    pub fn prepare(&self, preview: Preview, screen: Screen) -> Option<Layers> {
        let body = match preview.content {
            Content::Text(text) => self.text(&text, screen, Smoothing::current())?,
            Content::Image(mut pic) => {
                round_thumbnail(&mut pic, screen);
                Body::Image(pic)
            }
        };
        let icon = if let Some(source) = preview.icon {
            let handle = source.handle();
            let size = screen.icon_size();
            Some(self.icon(handle, size).or_else(|| gdi_icon(handle, size))?)
        } else {
            None
        };
        Some(Layers { icon, body })
    }
}

pub struct Frame {
    surface: Surface,
    position: POINT,
    screen: Screen,
    layers: Layers,
    dark: bool,
}

impl Frame {
    pub fn draw(layers: Layers, screen: Screen) -> Option<Self> {
        let dark = settings::dark();
        let image = layers.body.picture(dark);
        let body_width = screen.max_width - screen.available() + image.width as i32;
        let body_height = screen.px(56).max(image.height as i32 + 2 * screen.px(10));
        let margin = screen.px(12);
        let surface = Surface::new(body_width + 2 * margin, body_height + 2 * margin)?;
        let position = POINT {
            x: screen.work.left + (screen.work.right - screen.work.left - surface.width) / 2,
            y: screen.work.bottom - screen.px(18) + screen.px(12) - surface.height,
        };
        let mut frame = Self {
            surface,
            position,
            screen,
            layers,
            dark,
        };
        frame.paint();
        Some(frame)
    }

    pub fn refresh_theme(&mut self) -> bool {
        let dark = settings::dark();
        if self.dark == dark {
            return false;
        }
        self.dark = dark;
        self.paint();
        true
    }

    fn paint(&mut self) {
        let surface = &mut self.surface;
        panel(surface, self.screen, self.dark);
        let content = self.layers.body.picture(self.dark);
        let left = self.screen.px(12) + self.screen.px(16);
        if let Some(icon) = &self.layers.icon {
            surface.place(left, (surface.height - icon.height as i32) / 2, icon);
        }
        surface.place(
            left + self.screen.icon_space(),
            (surface.height - content.height as i32) / 2,
            content,
        );
    }

    pub fn present(&self, hwnd: HWND, fade: f32, transparency: Transparency) -> bool {
        let mut dest = self.position;
        // Only the animation moves the HUD. Blend the fully composed frame once.
        dest.y += ((1. - fade) * self.screen.px(6) as f32).round() as i32;
        let size = SIZE {
            cx: self.surface.width,
            cy: self.surface.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: transparency.alpha(fade),
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &dest,
                &size,
                self.surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(dpi: u32) -> Screen {
        let mut screen = Screen {
            work: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1040,
            },
            dpi,
            max_width: 0,
            show_source_icon: true,
        };
        screen.max_width = screen.px(120);
        screen
    }

    pub(super) fn check_text_pair(body: &Body) {
        let light = body.picture(false);
        let dark = body.picture(true);
        assert_eq!((light.width, light.height), (dark.width, dark.height));
        for (text, theme) in [(light, false), (dark, true)] {
            assert!(text.pixels.iter().all(|p| p[3] == 255));
            assert_eq!(text.pixels[0], background(theme));
            assert!(text
                .pixels
                .iter()
                .any(|p| p[1].abs_diff(background(theme)[1]) > 100));
        }
    }

    #[test]
    fn gdi_preserves_text_on_opaque_theme_backgrounds() {
        let renderer = Renderer::new();
        let mut screen = screen(192);
        screen.max_width = screen.px(420);
        for mode in [
            Smoothing::ClearType,
            Smoothing::Grayscale,
            Smoothing::Aliased,
        ] {
            let pair = gdi_text(
                &renderer,
                "No description, website, or topics provided.",
                screen,
                mode,
            )
            .unwrap();
            check_text_pair(&pair);
        }
    }

    #[test]
    fn hiding_source_icon_gives_text_and_thumbnails_the_full_inner_width() {
        for dpi in [96, 120, 144, 192, 240] {
            let with_icon = screen(dpi);
            let plain = Screen {
                show_source_icon: false,
                ..with_icon
            };
            assert_eq!(plain.available(), plain.max_width - 2 * plain.px(16));
            assert_eq!(
                plain.available() - with_icon.available(),
                plain.px(26) + plain.px(12)
            );
            assert_eq!(
                plain.image_bounds(),
                (plain.available() as usize, plain.px(96) as usize)
            );
        }
    }

    #[test]
    fn iconless_settings_preview_and_image_have_equal_side_insets() {
        let screen = Screen {
            show_source_icon: false,
            ..screen(192)
        };
        let sample = crate::windows::Request {
            id: 1,
            screen,
            settings: crate::model::Settings {
                width: 120,
                show_source_icon: false,
                ..Default::default()
            },
            notified: None,
        }
        .preview()
        .unwrap();
        assert!(sample.icon.is_none());
        let image = Preview {
            content: Content::Image(Picture {
                width: 80,
                height: 48,
                pixels: vec![[24, 91, 182, 255]; 80 * 48],
            }),
            icon: None,
        };
        let renderer = Renderer::new();
        for preview in [sample, image] {
            let layers = renderer.prepare(preview, screen).unwrap();
            assert!(layers.icon.is_none());
            let mut frame = Frame::draw(layers, screen).unwrap();
            let content = frame.layers.body.picture(frame.dark);
            let inset = (screen.px(12) + screen.px(16)) as usize;
            let stride = frame.surface.width as usize;
            assert_eq!(stride, 2 * inset + content.width);
            let y = (frame.surface.height as usize - content.height) / 2;
            let pixels = frame.surface.pixels();
            // The content and padding share an opaque base before the window fade.
            let middle = (y + content.height / 2) * stride;
            assert_eq!(pixels[middle + inset - 1], background(frame.dark));
            assert_eq!(
                pixels[middle + inset + content.width],
                background(frame.dark)
            );
            for (i, row) in content.pixels.chunks_exact(content.width).enumerate() {
                let start = (y + i) * stride + inset;
                for (x, pixel) in row.iter().enumerate().filter(|(_, p)| p[3] == 255) {
                    assert_eq!(pixels[start + x], *pixel);
                }
            }
        }
    }

    #[test]
    fn width_and_position_on_scaled_secondary_monitor() {
        let renderer = Renderer::new();
        for dpi in [96, 120, 144, 192, 240] {
            let screen = screen(dpi);
            let preview = Preview {
                content: Content::Text("A & B 你好 🪴 very long text".into()),
                icon: Some(Default::default()),
            };
            let mut frame =
                Frame::draw(renderer.prepare(preview, screen).unwrap(), screen).unwrap();
            let margin = screen.px(12);
            assert!(frame.surface.width - 2 * margin <= screen.max_width);
            assert!((2 * frame.position.x + frame.surface.width + 1920).abs() <= 1);
            assert_eq!(
                frame.position.y + frame.surface.height - margin,
                1040 - screen.px(18)
            );
            let pixels = frame.surface.pixels();
            assert_eq!(pixels[0][3], 0);
            assert!(pixels.iter().all(|p| p[..3].iter().all(|&c| c <= p[3])));
        }
    }

    #[test]
    fn text_and_wic_icon_at_200_percent() {
        let mut screen = screen(192);
        screen.max_width = screen.px(420);
        let renderer = Renderer::new();
        for mode in [
            Smoothing::ClearType,
            Smoothing::Grayscale,
            Smoothing::Aliased,
        ] {
            let pair = renderer
                .text("明天下午三点开会 50 MB", screen, mode)
                .expect("HUD text");
            check_text_pair(&pair);
            let text = pair.picture(false);
            assert!(text.width > 160 && text.width <= screen.available() as usize);
        }
        let source = crate::windows::icons::Icon::default();
        let icon = renderer
            .icon(source.handle(), screen.icon_size())
            .expect("WIC icon");
        assert_eq!((icon.width, icon.height), (52, 52));
        assert!(icon.pixels.iter().any(|p| (1..=254).contains(&p[3])));
    }

    #[test]
    fn theme_repaint_uses_the_exact_native_pixels_and_transparent_corners() {
        let preview = Preview {
            content: Content::Text("Hello".into()),
            icon: Some(Default::default()),
        };
        let layers = Renderer::new().prepare(preview, screen(96)).unwrap();
        let mut frame = Frame::draw(layers, screen(96)).unwrap();
        for dark in [false, true, false] {
            frame.dark = dark;
            frame.paint();
            let text = frame.layers.body.picture(dark);
            let x = (frame.screen.px(12) + frame.screen.px(16) + frame.screen.px(12)) as usize
                + frame.layers.icon.as_ref().unwrap().width;
            let y = (frame.surface.height as usize - text.height) / 2;
            let stride = frame.surface.width as usize;
            let pixels = frame.surface.pixels();
            assert_eq!(pixels[0][3], 0);
            for (i, row) in text.pixels.chunks_exact(text.width).enumerate() {
                let start = (y + i) * stride + x;
                assert_eq!(pixels[start - 1], background(dark));
                assert_eq!(&pixels[start..start + text.width], row);
                assert_eq!(pixels[start + text.width], background(dark));
            }
        }
    }
}
