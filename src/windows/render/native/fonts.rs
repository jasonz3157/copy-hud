use super::{Screen, BODY_DIP};
use ::windows::{
    core::{w, Interface, Result, BOOL, PCWSTR},
    Win32::Graphics::DirectWrite::*,
};
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct BodyFonts {
    variable: Option<(IDWriteFactory6, IDWriteFontCollection2)>,
    ui: PCWSTR,
    chinese: Option<(PCWSTR, IDWriteFontCollection)>,
}

unsafe fn installed(fonts: &IDWriteFontCollection, name: PCWSTR) -> bool {
    let mut exists = BOOL::default();
    fonts.FindFamilyName(name, &mut 0, &mut exists).is_ok() && exists.as_bool()
}

impl BodyFonts {
    pub(super) unsafe fn new(write: &IDWriteFactory) -> Result<Self> {
        let mut collection = None;
        write.GetSystemFontCollection(&mut collection, false)?;
        let first = |names: &[PCWSTR]| {
            let fonts = collection.as_ref()?;
            names.iter().copied().find(|&name| installed(fonts, name))
        };
        // DirectWrite exposes the variable family in the typographic model.
        // The older family model may expose just the named Text instance.
        let variable = write.cast::<IDWriteFactory6>().ok().and_then(|factory| {
            let families = factory
                .GetSystemFontCollection(false, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)
                .ok()?;
            installed(&families, w!("Segoe UI Variable")).then_some((factory, families))
        });
        let ui = first(&[
            w!("Segoe UI Variable Text"),
            w!("Segoe UI"),
            w!("Tahoma"),
            w!("Arial"),
        ])
        .unwrap_or(w!("Segoe UI"));
        let chinese = first(&[
            w!("Microsoft YaHei UI"),
            w!("Microsoft YaHei"),
            w!("Noto Sans CJK SC"),
        ])
        .zip(collection);
        Ok(Self {
            variable,
            ui,
            chinese,
        })
    }

    pub(super) fn gdi_family(&self, text: &str) -> PCWSTR {
        // GDI takes a single family for the line. Prefer the Chinese UI face
        // for Chinese text but keep accented Latin text in the UI face.
        if let Some((chinese, _)) = &self.chinese {
            if !text.is_ascii() && !chinese_runs(text).is_empty() {
                return *chinese;
            }
        }
        self.ui
    }

    pub(super) unsafe fn format(
        &self,
        write: &IDWriteFactory,
        screen: Screen,
    ) -> Result<IDWriteTextFormat> {
        // Optical size is in points. Keep the Text cut at every display scale,
        // even though the glyphs themselves are rasterized at physical size.
        let size = BODY_DIP as f32 * screen.dpi as f32 / 96.;
        let variable = self.variable.as_ref().and_then(|(factory, fonts)| {
            let axes = [
                DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                    value: 400.,
                },
                DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE,
                    value: BODY_DIP as f32 * 72. / 96.,
                },
            ];
            factory
                .CreateTextFormat(w!("Segoe UI Variable"), fonts, &axes, size, w!("zh-CN"))
                .and_then(|fmt| fmt.cast::<IDWriteTextFormat>())
                .ok()
        });
        let format = match variable {
            Some(format) => format,
            None => write.CreateTextFormat(
                self.ui,
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?,
        };
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        Ok(format)
    }

    pub(super) unsafe fn layout(
        &self,
        write: &IDWriteFactory,
        format: &IDWriteTextFormat,
        line: &str,
        width: i32,
        height: i32,
    ) -> Result<(IDWriteTextLayout, i32)> {
        let units: Vec<_> = line.encode_utf16().collect();
        // Glyph advances use physical pixels. The font size already accounts
        // for monitor DPI, so the layout's pixels-per-DIP stays at 1.
        let layout = write
            .CreateGdiCompatibleTextLayout(
                &units,
                format,
                width as f32,
                height as f32,
                1.,
                None,
                true,
            )
            .or_else(|_| write.CreateTextLayout(&units, format, width as f32, height as f32))?;
        if let Some((chinese, collection)) = &self.chinese {
            for range in chinese_runs(line) {
                // Use the same family model used to look up the UI face.
                if self.variable.is_some() {
                    layout.SetFontCollection(collection, range)?;
                }
                layout.SetFontFamilyName(*chinese, range)?;
            }
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok((
            layout,
            metrics.widthIncludingTrailingWhitespace.ceil() as i32,
        ))
    }
}

// Keep full-width punctuation with the Chinese face. DirectWrite ranges count
// UTF-16 units, and a selector or combining mark must stay with its base.
fn chinese_runs(line: &str) -> Vec<DWRITE_TEXT_RANGE> {
    let mut runs: Vec<DWRITE_TEXT_RANGE> = Vec::new();
    let mut position = 0;
    for grapheme in line.graphemes(true) {
        let length = grapheme.encode_utf16().count() as u32;
        let code = grapheme.chars().next().unwrap() as u32;
        if matches!(code, 0x3000..=0x303f | 0x3400..=0x4dbf | 0x4e00..=0x9fff |
            0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x323af)
        {
            match runs.last_mut() {
                Some(run) if run.startPosition + run.length == position => run.length += length,
                _ => runs.push(DWRITE_TEXT_RANGE {
                    startPosition: position,
                    length,
                }),
            }
        }
        position += length;
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_size_weight_and_mixed_font_runs() {
        unsafe {
            let graphics = super::super::Graphics::new().unwrap();
            let fonts = &graphics.fonts;
            for (dpi, em_size) in [(96, 14.), (120, 17.5), (192, 28.)] {
                let screen = Screen {
                    work: Default::default(),
                    dpi,
                    max_width: 840,
                    show_source_icon: true,
                };
                let format = fonts.format(&graphics.write, screen).unwrap();
                assert_eq!(format.GetFontSize(), em_size);
                assert_eq!(format.GetFontWeight(), DWRITE_FONT_WEIGHT_NORMAL);
                let (layout, _) = fonts
                    .layout(&graphics.write, &format, "文件 50 MB。", 840, 68)
                    .unwrap();
                let mut ui = [0; 128];
                format.GetFontFamilyName(&mut ui).unwrap();
                let name_at = |pos| {
                    let mut name = [0; 128];
                    layout.GetFontFamilyName(pos, &mut name, None).unwrap();
                    name
                };
                assert_eq!(name_at(3), ui);
                assert_eq!(name_at(6), ui);
                if let Some((chinese, _)) = &fonts.chinese {
                    let expected = chinese.as_wide();
                    let actual = name_at(0);
                    assert_eq!(&actual[..expected.len()], expected);
                    assert_eq!(actual[expected.len()], 0);
                    assert_eq!(name_at(8), name_at(0));
                }
            }
        }
    }

    #[test]
    fn mixed_text_ranges_respect_utf16_and_emoji() {
        let ranges = chinese_runs("📄文件 50 MB，已完成。");
        let spans: Vec<_> = ranges.iter().map(|r| (r.startPosition, r.length)).collect();
        assert_eq!(spans, [(2, 2), (10, 5)]);
        assert!(chinese_runs("50 MB 5.6...").is_empty());
        assert_eq!(chinese_runs("𠀀\u{e0100}字")[0].length, 5);
    }
}
