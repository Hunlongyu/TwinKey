use nsh_core::prelude::*;
use std::{fs, io, path::Path};

pub const BANNER: AdaptiveColor = AdaptiveColor::rgb(0x253f64, 0x263953);
pub const ON_BANNER: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0xf2f6fc);
pub const INK: AdaptiveColor = AdaptiveColor::rgb(0x202937, 0xecf0f6);
pub const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x546173, 0xb0bbca);
pub const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x305aa4, 0x9ebfff);
#[cfg(not(target_os = "android"))]
pub const ACCENT_DARK: AdaptiveColor = AdaptiveColor::rgb(0x214880, 0xc4d8ff);
pub const ON_ACCENT: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x10223d);
#[cfg(not(target_os = "android"))]
pub const HEADER: AdaptiveColor = AdaptiveColor::rgb(0xedf1f6, 0x191f28);
#[cfg(not(target_os = "android"))]
pub const PRESSED: AdaptiveColor = AdaptiveColor::rgb(0xdbe5f5, 0x364861);
#[cfg(not(target_os = "android"))]
pub const FIELD_BORDER: AdaptiveColor = AdaptiveColor::rgb(0x8995a7, 0x728199);
pub const TINT: AdaptiveColor = AdaptiveColor::rgb(0xeaf0f9, 0x29374b);
pub const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf3f5f8, 0x12161c);
pub const SURFACE: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x1e252f);
pub const LINE: AdaptiveColor = AdaptiveColor::rgb(0xdde3eb, 0x384352);

pub fn load(vault: &Path) -> Signal<Appearance> {
    let mode = match fs::read_to_string(vault.with_file_name("appearance")).as_deref() {
        Ok("dark") => Appearance::Dark,
        Ok("light") => Appearance::Light,
        _ => Appearance::System,
    };
    set_color_scheme(mode);
    signal(mode)
}

pub fn save(vault: &Path, mode: Appearance) -> io::Result<()> {
    let value = match mode {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    };
    fs::write(vault.with_file_name("appearance"), value)?;
    set_color_scheme(mode);
    Ok(())
}

pub fn resolved(color: AdaptiveColor) -> Hsla {
    if dark() { color.dark } else { color.light }
}
