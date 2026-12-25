//! Android's Open with hands NSH a content URI. ShareReceiver copies it into
//! cacheDir/nsh-shared-files/<UUID>/<display name> before notifying Rust.
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::Path,
    sync::Mutex,
};
use twinkey_core::{account::Result, language::text as tr, vault};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Backup,
    Qr,
}

impl Pick {
    pub fn limit(self) -> u64 {
        match self {
            Self::Qr => 16 * 1024 * 1024,
            Self::Backup => vault::LIMIT,
        }
    }

    fn for_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "bmp" => Some(Self::Qr),
            "twinkey" | "2fabackup" | "stratum" | "authpro" | "2fas" => Some(Self::Backup),
            _ => None,
        }
    }
}

pub struct Opened {
    pub name: String,
    pub kind: Pick,
    file: Mutex<File>,
}

fn uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_hexdigit(),
        })
}

fn unreadable() -> String {
    tr("无法读取所选文件。", "Could not read the selected file.").into()
}

impl Opened {
    pub fn take(app_cache: &Path, path: &Path) -> Result<Self> {
        // nsh_core::cache_dir() is cacheDir/nsh/<app id>. Never open or
        // delete an arbitrary path supplied through an external intent.
        let root = app_cache
            .parent()
            .filter(|p| p.ends_with("nsh"))
            .and_then(Path::parent)
            .filter(|p| p.is_absolute())
            .ok_or_else(unreadable)?
            .join("nsh-shared-files");
        let dir = path.parent().ok_or_else(unreadable)?;
        if dir.parent() != Some(root.as_path())
            || !dir.file_name().and_then(|s| s.to_str()).is_some_and(uuid)
            || !root.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        {
            return Err(unreadable());
        }
        let meta = path.symlink_metadata().map_err(|_| unreadable())?;
        if !meta.is_file() {
            return Err(unreadable());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(unreadable());
        }
        let result = (|| {
            let kind = Pick::for_path(path).ok_or_else(|| {
                tr(
                    "请选择二维码图片或支持的账户备份。",
                    "Choose a QR image or a supported account backup.",
                )
            })?;
            if meta.len() == 0 || meta.len() > kind.limit() {
                return Err(tr(
                    "文件为空或过大。二维码图片最多 16 MiB，备份最多 8 MiB。",
                    "Empty or oversized file. QR images can be up to 16 MiB and backups up to 8 MiB.",
                )
                .into());
            }
            Ok(Self {
                name: path
                    .file_name()
                    .ok_or_else(unreadable)?
                    .to_string_lossy()
                    .into_owned(),
                kind,
                file: Mutex::new(File::open(path).map_err(|_| unreadable())?),
            })
        })();
        // Unlink even unsupported or oversized copies. Only the read-only
        // descriptor survives until cancel, successful import or process exit.
        fs::remove_file(path).map_err(|_| unreadable())?;
        let _ = fs::remove_dir(dir);
        result
    }

    /// Called only after confirmation. A wrong password can be retried.
    pub fn read(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut file = self.file.lock().map_err(|_| unreadable())?;
        file.rewind().map_err(|_| unreadable())?;
        let mut bytes = Zeroizing::new(Vec::new());
        file.by_ref()
            .take(self.kind.limit() + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if bytes.len() as u64 > self.kind.limit() {
            return Err(unreadable());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const ID: &str = "81797d3b-e295-42e6-a107-27d521afda5e";

    fn fixture() -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "twinkey-open-{:x}",
            u64::from_le_bytes(vault::random().unwrap())
        ));
        let app = root.join("nsh/twinkey");
        let dir = root.join("nsh-shared-files").join(ID);
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(&dir).unwrap();
        (root, app, dir)
    }

    #[test]
    fn recognizes_only_supported_extensions() {
        for ext in ["png", "JPG", "jpeg", "bmp"] {
            assert_eq!(
                Pick::for_path(Path::new(&format!("QR.{ext}"))),
                Some(Pick::Qr)
            );
        }
        for ext in ["twinkey", "2fabackup", "stratum", "authpro", "2FAS"] {
            assert_eq!(
                Pick::for_path(Path::new(&format!("backup.{ext}"))),
                Some(Pick::Backup)
            );
        }
        for name in ["backup", "backup.json", "backup.twinkey.exe"] {
            assert_eq!(Pick::for_path(Path::new(name)), None);
        }
    }

    #[test]
    fn pending_backup_can_be_retried_after_unlink() {
        let (root, app, dir) = fixture();
        let path = dir.join("导出.TwinKey");
        fs::write(&path, b"sample").unwrap();
        let file = Opened::take(&app, &path).unwrap();
        assert_eq!(file.name, "导出.TwinKey");
        assert_eq!(file.kind, Pick::Backup);
        #[cfg(unix)]
        assert!(!path.exists());
        for _ in 0..2 {
            assert_eq!(file.read().unwrap().as_slice(), b"sample");
        }
        drop(file);
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cleans_rejected_copies_without_touching_untrusted_files() {
        let (root, app, dir) = fixture();
        for path in [
            root.join("private.png"),
            dir.parent().unwrap().join("backup.2fas"),
        ] {
            fs::write(&path, b"private").unwrap();
            assert!(Opened::take(&app, &path).is_err());
            assert_eq!(fs::read(path).unwrap(), b"private");
        }
        for (name, len) in [
            ("backup.json", 3),
            ("empty.png", 0),
            ("large.twinkey", vault::LIMIT + 1),
            ("large.jpeg", Pick::Qr.limit() + 1),
        ] {
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            File::create(&path).unwrap().set_len(len).unwrap();
            assert!(Opened::take(&app, &path).is_err());
            assert!(!path.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_links_inside_shared_cache() {
        let (root, app, dir) = fixture();
        let original = root.join("private");
        let link = dir.join("photo.png");
        fs::write(&original, b"private").unwrap();
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert!(Opened::take(&app, &link).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&original, &link).unwrap();
        assert!(Opened::take(&app, &link).is_err());
        assert_eq!(fs::read(original).unwrap(), b"private");
        fs::remove_dir_all(root).unwrap();
    }
}
