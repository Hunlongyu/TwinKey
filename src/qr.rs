use crate::account::{Account, Result};
use std::path::PathBuf;
use twinkey_core::qr::scan;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::read_clipboard_image;

#[cfg(windows)]
pub fn clipboard_has_image() -> bool {
    windows::clipboard_has_image()
}

#[cfg(unix)]
fn read_clipboard_image() -> Result<image::DynamicImage> {
    let mut cb = arboard::Clipboard::new().map_err(|_| "无法打开系统剪贴板。")?;
    let data = cb.get_image().map_err(|_| "剪贴板中没有可读取的图片。")?;
    if data.width > 4096 || data.height > 4096 {
        return Err("二维码图片过大，请裁切后重试。".into());
    }
    let pixels = image::RgbaImage::from_raw(
        data.width as u32,
        data.height as u32,
        data.bytes.into_owned(),
    )
    .ok_or("无效的剪贴板图片。")?;
    Ok(image::DynamicImage::ImageRgba8(pixels))
}
pub enum Source {
    File(PathBuf),
    Clipboard,
}

impl Source {
    pub fn read(self) -> Result<Account> {
        let image = match self {
            Self::File(path) => return twinkey_core::qr::from_file(&path),
            Self::Clipboard => read_clipboard_image()?,
        };
        scan(image)
    }
}
