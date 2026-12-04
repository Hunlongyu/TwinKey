use std::{
    fs, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

static ENGLISH: AtomicBool = AtomicBool::new(false);
pub const DEVELOPER_URL: &str = "https://github.com/Hunlongyu";
pub const PROJECT_URL: &str = "https://github.com/Hunlongyu/TwinKey";

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

fn resolve(preference: Option<&str>, system_language: &str) -> bool {
    match preference.map(str::trim) {
        Some("en") => true,
        Some("zh-CN") => false,
        _ => !system_language.eq_ignore_ascii_case("zh"),
    }
}

pub fn load(vault: &Path, system_language: &str) -> bool {
    let preference = fs::read_to_string(vault.with_file_name("language")).ok();
    let english = resolve(preference.as_deref(), system_language);
    ENGLISH.store(english, Ordering::Relaxed);
    english
}

pub fn save(vault: &Path, english: bool) -> io::Result<()> {
    fs::write(
        vault.with_file_name("language"),
        if english { "en" } else { "zh-CN" },
    )?;
    ENGLISH.store(english, Ordering::Relaxed);
    Ok(())
}

pub fn text(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

#[macro_export]
macro_rules! localized_format {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::language::english() {
            format!($en $(, $arg)*)
        } else {
            format!($zh $(, $arg)*)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn explicit_preference_overrides_system_language() {
        assert!(!resolve(None, "zh"));
        assert!(resolve(None, "ja"));
        assert!(resolve(None, "en"));
        assert!(resolve(Some("en"), "zh"));
        assert!(!resolve(Some("zh-CN"), "ja"));
        assert!(!resolve(Some("invalid"), "zh"));
    }
}
