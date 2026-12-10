use crate::account::Result;
use crate::language::text as tr;
use data_encoding::BASE64;
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use std::{
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub const ICON_SIDE: u32 = 96;
pub const INPUT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct CustomIcon {
    png: Arc<str>,
    pub pixels: Arc<[u8]>,
}

impl Serialize for CustomIcon {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.png)
    }
}

impl<'de> Deserialize<'de> for CustomIcon {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let png = String::deserialize(deserializer)?;
        if png.len() > 64 * 1024 {
            return Err(D::Error::custom(tr(
                "账户图标过大。",
                "Account icon is too large.",
            )));
        }
        let bytes = BASE64.decode(png.as_bytes()).map_err(D::Error::custom)?;
        let pixels = decode(&bytes, ICON_SIDE, ImageFormat::Png).map_err(D::Error::custom)?;
        if (pixels.width(), pixels.height()) != (ICON_SIDE, ICON_SIDE) {
            return Err(D::Error::custom(tr(
                "账户图标尺寸无效。",
                "Invalid account icon dimensions.",
            )));
        }
        Ok(Self {
            png: png.into(),
            pixels: pixels.into_rgba8().into_raw().into(),
        })
    }
}

impl CustomIcon {
    pub fn from_file(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(INPUT_LIMIT as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| tr("无法读取图标文件。", "Could not read icon file."))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > INPUT_LIMIT {
            return Err(tr(
                "请选择 8 MiB 以内的图标。",
                "Choose an icon no larger than 8 MiB.",
            )
            .into());
        }
        let pixels = if let Ok(format) = image::guess_format(bytes) {
            let thumb = decode(bytes, 4096, format)?
                .thumbnail(ICON_SIDE, ICON_SIDE)
                .into_rgba8();
            let mut square = RgbaImage::new(ICON_SIDE, ICON_SIDE);
            image::imageops::overlay(
                &mut square,
                &thumb,
                ((ICON_SIDE - thumb.width()) / 2).into(),
                ((ICON_SIDE - thumb.height()) / 2).into(),
            );
            square
        } else {
            if bytes.len() > 512 * 1024 {
                return Err(tr(
                    "SVG 图标不能超过 512 KiB。",
                    "SVG icons must be at most 512 KiB.",
                )
                .into());
            }
            let (rgba, _) = render_svg(bytes).ok_or(tr(
                "无法读取图标，请选择 SVG、PNG、JPEG 或 BMP 图片。",
                "Could not read icon. Choose an SVG, PNG, JPEG or BMP image.",
            ))?;
            RgbaImage::from_raw(ICON_SIDE, ICON_SIDE, rgba).expect("square SVG render buffer")
        };
        if !pixels.pixels().any(|p| p[3] != 0) {
            return Err(tr(
                "这张图片完全透明，请选择其他图标。",
                "Image is fully transparent. Choose another icon.",
            )
            .into());
        }
        let mut png = Cursor::new(Vec::new());
        pixels
            .write_to(&mut png, ImageFormat::Png)
            .map_err(|_| tr("无法保存图标。", "Could not save icon."))?;
        Ok(Self {
            png: BASE64.encode(png.get_ref()).into(),
            pixels: pixels.into_raw().into(),
        })
    }
}

fn decode(bytes: &[u8], max_side: u32, format: ImageFormat) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader.set_format(format);
    let mut limits = crate::qr::limits();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    reader.limits(limits);
    reader.decode().map_err(|_| {
        tr(
            "图片无法解码或尺寸过大。",
            "Image could not be decoded or is too large.",
        )
        .into()
    })
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountIcon {
    pub custom: Option<CustomIcon>,
    updated: u64,
}

impl AccountIcon {
    pub fn is_default(&self) -> bool {
        self.updated == 0 && self.custom.is_none()
    }

    pub fn set(&mut self, custom: Option<CustomIcon>) {
        if self.custom != custom {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.updated = now.max(self.updated.saturating_add(1));
            self.custom = custom;
        }
    }

    pub fn merge(&mut self, other: &Self) {
        // WebDAV batches have random filenames and may arrive in any order.
        let order = |icon: &Self| (icon.updated, icon.custom.as_ref().map(|c| c.png.clone()));
        if order(other) > order(self) {
            *self = other.clone();
        }
    }
}

pub fn render_svg(svg: &[u8]) -> Option<(Vec<u8>, bool)> {
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            resolve_data: Box::new(|_, _, _, _| None),
        },
    };
    let tree = usvg::Tree::from_str(
        std::str::from_utf8(svg).ok()?,
        &Default::default(),
        &resolvers,
    )
    .ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = ICON_SIDE as f32;
    let scale = side / w.max(h);
    let transform = tiny_skia::Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        (side - w * scale) / 2.,
        (side - h * scale) / 2.,
    );
    let mut pixmap = tiny_skia::Pixmap::new(ICON_SIDE, ICON_SIDE)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    if !pixmap.pixels().iter().any(|p| p.alpha() > 0) {
        return None;
    }
    Some((pixmap.take_demultiplied(), w > 2.3 * h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_portable_thumbnails_and_svg_cannot_load_external_images() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;
        let icon = CustomIcon::from_bytes(svg).unwrap();
        assert_eq!(&icon.pixels[..4], &[0; 4]);
        assert_eq!(
            &icon.pixels[48 * 96 * 4..48 * 96 * 4 + 4],
            &[255, 0, 0, 255]
        );
        let encoded = serde_json::to_string(&icon).unwrap();
        let restored: CustomIcon = serde_json::from_str(&encoded).unwrap();
        assert!(restored == icon);
        let raster = BASE64.decode(icon.png.as_bytes()).unwrap();
        assert!(CustomIcon::from_bytes(&raster).unwrap().pixels == icon.pixels);
        assert!(CustomIcon::from_bytes(b"not an image").is_err());
        assert!(CustomIcon::from_bytes(br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20" height="20"><image width="20" height="20" xlink:href="file:///icon.png"/></svg>"#).is_err());
        assert!(serde_json::from_str::<CustomIcon>(r#""aW52YWxpZA==""#).is_err());
    }
}
