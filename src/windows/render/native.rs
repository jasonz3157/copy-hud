// Both DirectWrite metrics and the bitmap are in physical display pixels.
// No intermediate system-DPI bitmap is stretched onto the target monitor.
use super::{
    background, fit_text, foreground, gdi_text, Body, Picture, Pixel, Screen, Smoothing, BODY_DIP,
};
use ::windows::{
    core::Result,
    Win32::{
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HMONITOR,
            Imaging::*,
        },
        System::Com::*,
        UI::WindowsAndMessaging::HICON,
    },
};
use std::ptr::null;
use windows_sys::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONEAREST};

mod fonts;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct Graphics {
    wic: IWICImagingFactory,
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    fonts: fonts::BodyFonts,
    _apartment: Apartment,
}

// Only factories live across copies. Drop COM interfaces on the worker that
// created them, before the apartment is uninitialized.
pub(crate) struct Renderer(Option<Graphics>);

impl Renderer {
    pub fn new() -> Self {
        Self(unsafe { Graphics::new().ok() })
    }

    pub(super) fn text(&self, text: &str, screen: Screen, smoothing: Smoothing) -> Option<Body> {
        let gdi = || gdi_text(self, text, screen, smoothing);
        let Some(graphics) = &self.0 else {
            return gdi();
        };
        // Offscreen targets have no monitor of their own. Use the destination
        // display's Windows calibration, including gamma and RGB/BGR geometry.
        let params = unsafe {
            let monitor = MonitorFromRect(&screen.work, MONITOR_DEFAULTTONEAREST);
            graphics
                .write
                .CreateMonitorRenderingParams(HMONITOR(monitor))
                .or_else(|_| graphics.write.CreateRenderingParams())
                .ok()
        };
        let directwrite = || {
            unsafe { graphics.text(text, screen, smoothing, params.as_ref()).ok() }.filter(|body| {
                body.picture(false)
                    .pixels
                    .iter()
                    .any(|p| *p != background(false))
            })
        };
        // With a flat profile DirectWrite silently renders grayscale even
        // when Windows has ClearType enabled. Let GDI select its native
        // ClearType renderer instead of inventing a subpixel order.
        if smoothing == Smoothing::ClearType
            && !params.as_ref().is_some_and(|p| unsafe {
                p.GetClearTypeLevel() > 0. && p.GetPixelGeometry() != DWRITE_PIXEL_GEOMETRY_FLAT
            })
        {
            gdi().or_else(directwrite)
        } else {
            directwrite().or_else(gdi)
        }
    }

    pub(super) fn gdi_family(&self, text: &str) -> Option<windows_sys::core::PCWSTR> {
        Some(self.0.as_ref()?.fonts.gdi_family(text).as_ptr())
    }

    pub(super) fn icon(&self, icon: super::HICON, size: i32) -> Option<Picture> {
        unsafe { self.0.as_ref()?.icon(HICON(icon), size as u32).ok() }
            .filter(|picture| picture.pixels.iter().any(|p| p[3] != 0))
    }
}

impl Graphics {
    unsafe fn new() -> Result<Self> {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let apartment = Apartment;
        let wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        // Parallel renderer tests run in separate COM apartments. Keep their
        // font collections independent, as in separate application runs.
        let factory_type = if cfg!(test) {
            DWRITE_FACTORY_TYPE_ISOLATED
        } else {
            DWRITE_FACTORY_TYPE_SHARED
        };
        let write: IDWriteFactory = DWriteCreateFactory(factory_type)?;
        let fonts = fonts::BodyFonts::new(&write)?;
        Ok(Self {
            wic,
            d2d,
            write,
            fonts,
            _apartment: apartment,
        })
    }

    unsafe fn text(
        &self,
        text: &str,
        screen: Screen,
        smoothing: Smoothing,
        params: Option<&IDWriteRenderingParams>,
    ) -> Result<Body> {
        let limit = screen.available();
        let height = screen.px(34);
        let format = self.fonts.format(&self.write, screen)?;
        // Truncation must measure the very same family runs that we draw.
        let layout = |line: &str| self.fonts.layout(&self.write, &format, line, limit, height);
        let (mut run, mut width) = layout(text)?;
        if width > limit {
            let fitted = fit_text(text, limit, |s| layout(s).map_or(i32::MAX, |(_, w)| w));
            (run, width) = layout(&fitted)?;
        }
        let width = width.clamp(1, limit) as u32;
        let bitmap = self.wic.CreateBitmap(
            width,
            height as u32,
            &GUID_WICPixelFormat32bppBGR,
            WICBitmapCacheOnLoad,
        )?;
        let target = self.d2d.CreateWicBitmapRenderTarget(
            &bitmap,
            &D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.,
                dpiY: 96.,
                ..Default::default()
            },
        )?;
        if let Some(params) = params {
            target.SetTextRenderingParams(params);
        }
        target.SetTextAntialiasMode(match smoothing {
            Smoothing::ClearType => D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
            Smoothing::Grayscale => D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            Smoothing::Aliased => D2D1_TEXT_ANTIALIAS_MODE_ALIASED,
        });
        let draw = |dark| -> Result<Picture> {
            let brush = target.CreateSolidColorBrush(&color(foreground(dark)), None)?;
            target.BeginDraw();
            target.Clear(Some(&color(background(dark))));
            target.DrawTextLayout(
                Default::default(),
                &run,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            target.EndDraw(None, None)?;
            let mut picture = read_pixels(&bitmap, width, height as u32)?;
            // 32bppBGR's unused byte is undefined. Only the panel's rounded
            // outline and shadow should be transparent in the layered window.
            for pixel in &mut picture.pixels {
                pixel[3] = 255;
            }
            Ok(picture)
        };
        Ok(Body::Text {
            light: draw(false)?,
            dark: draw(true)?,
        })
    }

    unsafe fn icon(&self, icon: HICON, size: u32) -> Result<Picture> {
        let bitmap = self.wic.CreateBitmapFromHICON(icon)?;
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &bitmap)?;
        let (mut w, mut h) = (0, 0);
        source.GetSize(&mut w, &mut h)?;
        if (w, h) == (size, size) {
            return read_pixels(&source, size, size);
        }
        let scaler = self.wic.CreateBitmapScaler()?;
        let mode = if w > size {
            WICBitmapInterpolationModeFant
        } else {
            WICBitmapInterpolationModeCubic
        };
        scaler.Initialize(&source, size, size, mode)?;
        read_pixels(&scaler, size, size)
    }
}

fn color([b, g, r, _]: Pixel) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.,
        g: g as f32 / 255.,
        b: b as f32 / 255.,
        a: 1.,
    }
}

unsafe fn read_pixels(source: &IWICBitmapSource, width: u32, height: u32) -> Result<Picture> {
    let mut pixels = vec![[0u8; 4]; (width * height) as usize];
    source.CopyPixels(null(), width * 4, pixels.as_flattened_mut())?;
    Ok(Picture {
        width: width as usize,
        height: height as usize,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directwrite_cleartype_at_200_percent_without_gdi_fallback() {
        unsafe {
            let graphics = Graphics::new().unwrap();
            let screen = Screen {
                work: Default::default(),
                dpi: 192,
                max_width: 840,
                show_source_icon: true,
            };
            // Exercise Direct2D even on test displays with no subpixel profile.
            let params = graphics
                .write
                .CreateCustomRenderingParams(
                    2.2,
                    1.,
                    1.,
                    DWRITE_PIXEL_GEOMETRY_RGB,
                    DWRITE_RENDERING_MODE_DEFAULT,
                )
                .unwrap();
            for sample in [
                "No description, website, or topics provided.",
                &"文件 50 MB。".repeat(8),
            ] {
                let body = graphics
                    .text(sample, screen, Smoothing::ClearType, Some(&params))
                    .unwrap();
                super::super::tests::check_text_pair(&body);
                assert!(body.picture(false).width <= screen.available() as usize);
            }
        }
    }
}
