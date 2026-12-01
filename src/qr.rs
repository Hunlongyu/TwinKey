use crate::account::{Account, Result};
use clipboard_win::{Clipboard, formats, raw};
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader};
use std::{io::Cursor, path::PathBuf};

const IMAGE_ERROR: &str = "图片格式无效或超过 4096 × 4096，请裁切二维码后重试。";
const FILE_LIMIT: u64 = 16 * 1024 * 1024;
// A packed 4096 × 4096 BGRA screenshot plus its DIB header and palette.
const CLIPBOARD_LIMIT: usize = 65 * 1024 * 1024;

pub enum Source {
    File(PathBuf),
    Clipboard,
}

impl Source {
    pub fn read(self) -> Result<Account> {
        let image = match self {
            Self::File(path) => {
                if path.metadata().map_err(|_| "无法读取图片。")?.len() > FILE_LIMIT {
                    return Err("二维码图片请小于 16 MiB。".into());
                }
                let mut reader = ImageReader::open(path)
                    .map_err(|_| "无法打开图片。")?
                    .with_guessed_format()
                    .map_err(|_| IMAGE_ERROR)?;
                reader.limits(limits());
                reader.decode().map_err(|_| IMAGE_ERROR)?
            }
            Self::Clipboard => read_clipboard_image()?,
        };
        scan(image)
    }
}

fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits
}

#[derive(Clone, Copy)]
enum Encoding {
    Png,
    Dib,
}

fn clipboard_formats() -> impl Iterator<Item = (u32, Encoding)> {
    ["PNG", "image/png"]
        .into_iter()
        .filter_map(|name| raw::register_format(name).map(|id| (id.get(), Encoding::Png)))
        .chain([
            (formats::CF_DIB, Encoding::Dib),
            (formats::CF_DIBV5, Encoding::Dib),
        ])
}

pub fn clipboard_has_image() -> bool {
    clipboard_formats().any(|(id, _)| raw::is_format_avail(id))
}

fn read_clipboard_image() -> Result<DynamicImage> {
    let mut error = "剪贴板中没有图片，请先复制二维码图片或截图。";
    let sequence = clipboard_win::seq_num();
    for (format, encoding) in clipboard_formats().filter(|(id, _)| raw::is_format_avail(*id)) {
        let bytes = {
            let _clipboard = Clipboard::new_attempts(12).map_err(|_| "剪贴板正被占用，请重试。")?;
            if clipboard_win::seq_num() != sequence {
                return Err("剪贴板内容已更改，请重试。".into());
            }
            let Some(size) = raw::size(format) else {
                error = "无法读取剪贴板图片。";
                continue;
            };
            if size.get() > CLIPBOARD_LIMIT {
                error = IMAGE_ERROR;
                continue;
            }
            let mut bytes = Vec::with_capacity(size.get());
            if raw::get_vec(format, &mut bytes).is_err() {
                error = "无法读取剪贴板图片。";
                continue;
            }
            bytes
        };
        match decode_clipboard(encoding, &bytes) {
            Ok(image) => return Ok(image),
            Err(_) => error = IMAGE_ERROR,
        }
    }
    Err(error.into())
}

fn decode_clipboard(encoding: Encoding, bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    let bmp;
    let (data, format) = match encoding {
        Encoding::Png => (bytes, ImageFormat::Png),
        Encoding::Dib => {
            bmp = dib_to_bmp(bytes).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid packed DIB header")
            })?;
            (bmp.as_slice(), ImageFormat::Bmp)
        }
    };
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    reader.decode()
}

// Windows omits the BMP file header. Supply an explicit pixel offset: V4/V5
// bit masks are inside the DIB header, whereas INFOHEADER masks follow it.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |i: usize| Some(u16::from_le_bytes(dib.get(i..i + 2)?.try_into().ok()?));
    let dword = |i: usize| Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
    let header = dword(0)?;
    let (depth, colors, entry_size, masks) = match header {
        12 => (word(10)?, 0, 3, 0),
        40 | 52 | 56 | 108 | 124 => {
            let masks = match (header, dword(16)?) {
                (40, 3) => 12,
                (40, 6) => 16,
                _ => 0,
            };
            (word(14)?, dword(32)?, 4, masks)
        }
        _ => return None,
    };
    let entries = if colors == 0 && depth <= 8 {
        1 << depth
    } else {
        colors
    };
    let offset = header
        .checked_add(masks)?
        .checked_add(entries.checked_mul(entry_size)?)?;
    let size = u32::try_from(dib.len()).ok()?;
    if offset >= size {
        return None;
    }
    let mut bmp = Vec::with_capacity(dib.len() + 14);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&size.checked_add(14)?.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&offset.checked_add(14)?.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

fn scan(image: DynamicImage) -> Result<Account> {
    // A copied PNG can have transparent white space around its black modules.
    let pixels = if image.color().has_alpha() {
        let luma_alpha = image.into_luma_alpha8();
        GrayImage::from_fn(luma_alpha.width(), luma_alpha.height(), |x, y| {
            let [gray, alpha] = luma_alpha.get_pixel(x, y).0.map(u16::from);
            image::Luma([((gray * alpha + 255 * (255 - alpha)) / 255) as u8])
        })
    } else {
        image.into_luma8()
    };
    let mut image = rqrr::PreparedImage::prepare(pixels);
    for grid in image.detect_grids() {
        if let Ok((_, uri)) = grid.decode()
            && let Ok(account) = Account::from_uri(&uri)
        {
            return Ok(account);
        }
    }
    Err("未找到 TOTP 二维码。请裁切到单个清晰的账户二维码后重试。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn detects_qr_in_clipboard_screenshot_and_transparent_png() {
        let fixture = image::load_from_memory(include_bytes!("../tests/fixtures/public-totp.png"))
            .unwrap()
            .into_luma8();
        let mut screenshot = RgbaImage::from_pixel(1024, 768, Rgba([242, 244, 246, 255]));
        for (x, y, pixel) in fixture.enumerate_pixels() {
            let gray = pixel[0];
            screenshot.put_pixel(x + 541, y + 257, Rgba([gray, gray, gray, 255]));
        }
        let mut bmp = Cursor::new(Vec::new());
        screenshot.write_to(&mut bmp, ImageFormat::Bmp).unwrap();
        let dib = decode_clipboard(Encoding::Dib, &bmp.get_ref()[14..]).unwrap();
        assert_eq!(scan(dib).unwrap().issuer, "Fixture");

        let transparent = RgbaImage::from_fn(fixture.width(), fixture.height(), |x, y| {
            Rgba([0, 0, 0, 255 - fixture.get_pixel(x, y)[0]])
        });
        let mut png = Cursor::new(Vec::new());
        transparent.write_to(&mut png, ImageFormat::Png).unwrap();
        let decoded = decode_clipboard(Encoding::Png, png.get_ref()).unwrap();
        assert_eq!(scan(decoded).unwrap().code(0), "282760");
    }

    #[test]
    fn rejects_unreadable_oversized_and_non_qr_images() {
        assert!(decode_clipboard(Encoding::Dib, &[0; 40]).is_err());
        let mut oversized = Cursor::new(Vec::new());
        GrayImage::new(4097, 1)
            .write_to(&mut oversized, ImageFormat::Bmp)
            .unwrap();
        assert!(decode_clipboard(Encoding::Dib, &oversized.get_ref()[14..]).is_err());
        assert!(scan(DynamicImage::new_rgb8(100, 100)).is_err());
    }
}
