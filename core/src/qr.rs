use crate::account::{Account, Result};
use image::{DynamicImage, GrayImage, ImageReader};
use std::path::Path;

pub fn from_file(path: &Path) -> Result<Account> {
    if path.metadata().map_err(|_| "无法读取图片。")?.len() > 16 * 1024 * 1024 {
        return Err("二维码图片请小于 16 MiB。".into());
    }
    let mut reader = ImageReader::open(path)
        .map_err(|_| "无法打开图片。")?
        .with_guessed_format()
        .map_err(|_| "无法识别图片格式。")?;
    reader.limits(limits());
    scan(reader.decode().map_err(|_| "无法解码二维码图片。")?)
}
pub fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits
}

pub fn scan(image: DynamicImage) -> Result<Account> {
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

pub fn from_bytes(bytes: &[u8]) -> Result<Account> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("二维码图片请小于 16 MiB。".into());
    }
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "无法识别图片格式。")?;
    reader.limits(limits());
    scan(reader.decode().map_err(|_| "无法解码二维码图片。")?)
}
