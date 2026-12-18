// Small preview in premultiplied BGRA, the pixel format of UpdateLayeredWindow.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

type Bounds = (usize, usize);

fn thumbnail(
    w: usize,
    h: usize,
    bounds: Bounds,
    pixel: impl Fn(usize, usize) -> [u8; 4],
) -> Picture {
    let scale = (bounds.0 as f64 / w as f64)
        .min(bounds.1 as f64 / h as f64)
        .min(1.0);
    let width = ((w as f64 * scale).round() as usize).max(1);
    let height = ((h as f64 * scale).round() as usize).max(1);
    let mut pixels = Vec::with_capacity(width * height);
    // Four samples per output pixel. Compute the column offsets once for
    // all rows. On a 4K image we touch only the points the HUD needs.
    let samples = |i, source, target| [1, 3].map(|d| (4 * i + d) * source / (4 * target));
    let columns: Vec<_> = (0..width).map(|x| samples(x, w, width)).collect();
    for y in 0..height {
        let rows = samples(y, h, height);
        for &xs in &columns {
            let mut sum = [0u32; 4];
            for sy in rows {
                for sx in xs {
                    let p = pixel(sx, sy);
                    for c in 0..3 {
                        sum[c] += p[c] as u32 * p[3] as u32;
                    }
                    sum[3] += p[3] as u32 * 255;
                }
            }
            pixels.push(sum.map(|n| ((n + 510) / 1020) as u8));
        }
    }
    Picture {
        width,
        height,
        pixels,
    }
}

// A packed Windows DIB has no BITMAPFILEHEADER. Never pass untrusted offsets,
// masks, dimensions or row lengths to a GDI drawing function.
pub fn dib(data: &[u8], bounds: Bounds) -> Option<Picture> {
    let uint = |i| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let header = uint(0)? as usize;
    if !matches!(header, 40 | 52 | 56 | 108 | 124) || header > data.len() {
        return None;
    }
    let width = uint(4)? as usize;
    let signed_height = uint(8)? as i32;
    let height = signed_height.unsigned_abs() as usize;
    if !(1..=65536).contains(&width) || !(1..=65536).contains(&height) {
        return None;
    }
    let planes_depth = uint(12)?;
    let depth = (planes_depth >> 16) as usize;
    let compression = uint(16)?;
    if planes_depth & 65535 != 1 || !matches!(depth, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let (masks, extra) = match compression {
        0 if depth == 16 => ([0x1f, 0x3e0, 0x7c00, 0], 0),
        0 => ([0xff, 0xff00, 0xff0000, 0], 0),
        3 | 6 if matches!(depth, 16 | 32) => {
            let alpha = if header >= 56 || compression == 6 {
                uint(52)?
            } else {
                0
            };
            let extra = if header != 40 {
                0
            } else if compression == 6 {
                16
            } else {
                12
            };
            ([uint(48)?, uint(44)?, uint(40)?, alpha], extra)
        }
        _ => return None,
    };
    let mut colors = uint(32)? as usize;
    if depth <= 8 {
        if colors == 0 {
            colors = 1 << depth;
        }
        if colors > 1 << depth {
            return None;
        }
    }
    let start = header + extra;
    let offset = start.checked_add(colors.checked_mul(4)?)?;
    let stride = (width * depth).div_ceil(32) * 4;
    let bytes = data.get(offset..offset.checked_add(stride.checked_mul(height)?)?)?;
    let palette = &data[start..offset];

    // Specialize the common 24-bit screenshot and 32-bit BGRA paths outside
    // the sampling loop. BI_RGB's fourth byte is padding, not alpha.
    let row_start = |y| {
        let row = if signed_height > 0 { height - 1 - y } else { y };
        row * stride
    };
    if depth == 24 || (depth == 32 && masks == [0xff, 0xff00, 0xff0000, 0]) {
        let step = depth / 8;
        return Some(thumbnail(width, height, bounds, |x, y| {
            let p = row_start(y) + x * step;
            [bytes[p], bytes[p + 1], bytes[p + 2], 255]
        }));
    }
    if depth == 32 && masks == [0xff, 0xff00, 0xff0000, 0xff000000] {
        return Some(thumbnail(width, height, bounds, |x, y| {
            let p = row_start(y) + x * 4;
            [bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]]
        }));
    }
    Some(thumbnail(width, height, bounds, |x, y| {
        let p = &bytes[row_start(y) + x * depth / 8..];
        if depth <= 8 {
            let shift = 8 - depth - x * depth % 8;
            let index = (p[0] as usize >> shift) & ((1 << depth) - 1);
            if index >= colors {
                return [0; 4];
            }
            let entry = &palette[index * 4..];
            return [entry[0], entry[1], entry[2], 255];
        }
        let value = if depth == 16 {
            u16::from_le_bytes([p[0], p[1]]) as u32
        } else {
            u32::from_le_bytes([p[0], p[1], p[2], p[3]])
        };
        masks.map(|m| {
            if m == 0 {
                255
            } else {
                (((value & m) as u64 * 255) / m as u64) as u8
            }
        })
    }))
}

pub fn png(data: &[u8], bounds: Bounds) -> Option<Picture> {
    use png::{ColorType, Decoder, Transformations};
    let mut decoder = Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let size = reader.output_buffer_size()?;
    if size > 64 * 1024 * 1024 || reader.info().width > 65536 || reader.info().height > 65536 {
        return None;
    }
    let mut bytes = vec![0; size];
    let info = reader.next_frame(&mut bytes).ok()?;
    Some(thumbnail(
        info.width as usize,
        info.height as usize,
        bounds,
        |x, y| {
            let p = &bytes[y * info.line_size + x * info.color_type.samples()..];
            match info.color_type {
                ColorType::Rgb => [p[2], p[1], p[0], 255],
                ColorType::Rgba => [p[2], p[1], p[0], p[3]],
                ColorType::Grayscale => [p[0], p[0], p[0], 255],
                ColorType::GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
                ColorType::Indexed => unreachable!("EXPAND converts indexed pixels to RGB or RGBA"),
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bitmap(width: u32, height: i32, depth: u32) -> Vec<u8> {
        let mut data = vec![0; 40];
        for (i, n) in [40, width, height as u32, 1 | (depth << 16)]
            .iter()
            .enumerate()
        {
            data[4 * i..4 * i + 4].copy_from_slice(&n.to_le_bytes());
        }
        data
    }
    #[test]
    fn bottom_up_padded_and_top_down() {
        let mut data = bitmap(1, 2, 24);
        data.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(
            dib(&data, (5, 5)).unwrap().pixels,
            [[4, 5, 6, 255], [1, 2, 3, 255]]
        );
        let mut data = bitmap(1, -2, 32);
        data.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(
            dib(&data, (5, 5)).unwrap().pixels,
            [[1, 2, 3, 255], [4, 5, 6, 255]]
        );
    }

    #[test]
    fn uhd_screenshot_only_samples_thumbnail_pixels() {
        use std::cell::Cell;
        let reads = Cell::new(0);
        let image = thumbnail(3840, 2160, (352, 192), |x, y| {
            assert!(x < 3840 && y < 2160);
            reads.set(reads.get() + 1);
            [1, 2, 3, 255]
        });
        assert_eq!((image.width, image.height), (341, 192));
        assert_eq!(reads.get(), 341 * 192 * 4);
        assert_eq!(image.pixels.last(), Some(&[1, 2, 3, 255]));
    }

    #[test]
    fn screenshot_bgra_with_alpha_and_24_bit_row_padding() {
        let mut v5 = bitmap(2, -1, 32);
        v5.resize(124, 0);
        v5[0] = 124;
        v5[16] = 3;
        v5[40..56].copy_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 255]);
        v5.extend([20, 40, 80, 128, 100, 10, 40, 0]);
        assert_eq!(
            dib(&v5, (2, 1)).unwrap().pixels,
            [[10, 20, 40, 128], [0; 4]]
        );
        let mut rgb = bitmap(2, 2, 24);
        rgb.extend([1, 2, 3, 3, 4, 5, 0, 0, 5, 6, 7, 7, 8, 9, 0, 0]);
        assert_eq!(dib(&rgb, (1, 1)).unwrap().pixels, [[4, 5, 6, 255]]);
    }
    #[test]
    fn packed_palette_and_bitfields() {
        let mut data = bitmap(2, 1, 1);
        data.extend([1, 2, 3, 0, 4, 5, 6, 0, 128, 0, 0, 0]);
        assert_eq!(
            dib(&data, (5, 5)).unwrap().pixels,
            [[4, 5, 6, 255], [1, 2, 3, 255]]
        );
        let mut data = bitmap(1, 1, 16);
        data[16] = 3;
        data.extend([0, 248, 0, 0, 224, 7, 0, 0, 31, 0, 0, 0, 224, 7, 0, 0]);
        assert_eq!(dib(&data, (5, 5)).unwrap().pixels, [[0, 255, 0, 255]]);
    }
    #[test]
    fn malformed_data_is_rejected() {
        for data in [
            vec![],
            bitmap(0, 1, 32),
            bitmap(99, 99, 32),
            bitmap(1, i32::MIN, 32),
            vec![255; 999],
        ] {
            assert!(dib(&data, (8, 8)).is_none());
            assert!(png(&data, (8, 8)).is_none());
        }
    }
    #[test]
    fn png_alpha_and_aspect_ratio() {
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, 8, 4);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[200, 100, 50, 128].repeat(32))
            .unwrap();
        let img = png(&data, (5, 2)).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        assert_eq!(img.pixels[0], [25, 50, 100, 128]);
    }
}
