use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use twinkey_core::language::text as tr;

use data_encoding::HEXLOWER;
use ring::digest::{self, SHA256};
use serde::{Deserialize, Serialize};
use tempfile::{Builder, NamedTempFile};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
            FILE_SHARE_READ, FileDispositionInfo, MoveFileExW, ReplaceFileW,
            SetFileInformationByHandle,
        },
    },
    core::HSTRING,
};
use zip::ZipArchive;

const PROGRAM: &str = "twinkey.exe";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const BACKUP_PREFIX: &str = ".twinkey-previous-";
const MAX_PROGRAM: u64 = 128 * 1024 * 1024;
const MAX_NOTICES: u64 = 32 * 1024 * 1024;
type InstallResult<T> = Result<T, Box<dyn std::error::Error>>;

/// The caller supplies its size- and SHA-256-verified file handle, rewound for reading.
pub fn install(archive: File) -> Result<(), String> {
    let run = || -> InstallResult<()> {
        let exe = std::env::current_exe()?;
        install_at(archive, &exe, &record_path(&exe)?)
    };
    run().map_err(|e| {
        twinkey_core::localized_format!("无法安装更新：{e}", "Could not install update: {e}")
    })
}

/// A mapped Windows image can only be removed after the previous process exits.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe()
        && let Ok(record) = record_path(&exe)
    {
        let _ = cleanup_at(&exe, &record);
    }
}

fn record_path(exe: &Path) -> InstallResult<PathBuf> {
    let appdata = std::env::var_os("LOCALAPPDATA").ok_or(tr(
        "无法确定 Windows 本地数据目录。",
        "Could not locate Windows local data directory.",
    ))?;
    let key = digest::digest(&SHA256, exe.canonicalize()?.as_os_str().as_encoded_bytes());
    Ok(PathBuf::from(appdata)
        .join("TwinKey")
        .join(format!("update-{}.json", HEXLOWER.encode(key.as_ref()))))
}

fn unpack(archive: File, stage: &Path) -> InstallResult<()> {
    let mut zip = ZipArchive::new(archive)?;
    if zip.len() != 2 {
        return Err(tr(
            "更新包必须包含程序和第三方声明两个文件。",
            "The update must contain the executable and third-party notices.",
        )
        .into());
    }
    zip.validate_header_consistency()?;
    for (name, limit) in [(PROGRAM, MAX_PROGRAM), (NOTICES, MAX_NOTICES)] {
        let entry = zip.get_by_raw_name(name.as_bytes()).map_err(|_| {
            tr(
                "更新包缺少必需文件或文件无法读取。",
                "A required file is missing or unreadable in the update package.",
            )
        })?;
        let file_type = entry.unix_mode().unwrap_or(0) & 0o170000;
        let size = entry.size();
        if !entry.is_file() || !matches!(file_type, 0 | 0o100000) || !(1..=limit).contains(&size) {
            return Err(tr(
                "更新包文件类型或大小异常。",
                "Unexpected file type or size in update.",
            )
            .into());
        }
        let mut output = File::create_new(stage.join(name))?;
        if io::copy(&mut entry.take(size + 1), &mut output)? != size {
            return Err(tr("更新包解压长度异常。", "Unexpected unpacked update size.").into());
        }
        output.sync_all()?;
    }
    // Avoid replacing a working program with an HTML response or a wrong-architecture image.
    let mut exe = File::open(stage.join(PROGRAM))?;
    let mut dos = [0; 64];
    exe.read_exact(&mut dos)?;
    let pe_offset = u32::from_le_bytes(dos[60..64].try_into()?);
    exe.seek(SeekFrom::Start(u64::from(pe_offset)))?;
    let mut header = [0; 26];
    exe.read_exact(&mut header)?;
    if &dos[..2] != b"MZ" || &header[..6] != b"PE\0\0\x64\x86" || header[24..] != [0x0b, 0x02] {
        return Err(tr(
            "更新包缺少有效的 Windows x64 程序。",
            "Missing valid Windows x64 executable in update.",
        )
        .into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct PendingBackup {
    filename: String,
    sha256: String,
}

fn file_digest(mut file: &File) -> io::Result<String> {
    let mut hash = digest::Context::new(&SHA256);
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(HEXLOWER.encode(hash.finish().as_ref()));
        }
        hash.update(&buffer[..count]);
    }
}

// Deny other writers and renames while verifying and deleting the same file object.
fn open_for_cleanup(path: &Path) -> io::Result<File> {
    File::options()
        .access_mode(FILE_GENERIC_READ.0 | DELETE.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

fn delete_on_close(file: &File) -> windows::core::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    }
}

fn cleanup_at(exe: &Path, record: &Path) -> InstallResult<()> {
    let record = open_for_cleanup(record)?;
    let pending: PendingBackup = serde_json::from_reader((&record).take(1024))?;
    let suffix = pending
        .filename
        .strip_prefix(BACKUP_PREFIX)
        .ok_or(tr("更新记录无效。", "Invalid update record."))?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(tr(
            "更新记录中的备份名无效。",
            "Invalid backup name in update record.",
        )
        .into());
    }
    let backup = exe.with_file_name(&pending.filename);
    match open_for_cleanup(&backup) {
        Ok(file) => {
            if file.metadata()?.is_file() && file_digest(&file)? == pending.sha256 {
                delete_on_close(&file)?;
            }
            // An interrupted install can leave an empty reservation. A changed file
            // belongs to whoever changed it. Retire the stale record in either case.
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    delete_on_close(&record)?;
    Ok(())
}

fn install_at(archive: File, exe: &Path, record: &Path) -> InstallResult<()> {
    let parent = exe.parent().ok_or(tr(
        "无法确定程序目录。",
        "Could not locate application directory.",
    ))?;
    let stage = Builder::new()
        .prefix(".twinkey-update-")
        .tempdir_in(parent)?;
    unpack(archive, stage.path())?;
    let notices = parent.join(NOTICES);
    let old_notices = stage.path().join("previous-notices");
    let had_notices = match fs::symlink_metadata(&notices) {
        Ok(m) if m.is_file() => {
            fs::copy(&notices, &old_notices)?;
            true
        }
        Ok(_) => {
            return Err(tr(
                "声明文件位置已被占用。",
                "The notices file location is already occupied.",
            )
            .into());
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };

    if !fs::symlink_metadata(exe)?.is_file() {
        return Err(tr(
            "当前程序不是普通文件。",
            "The current executable is not a regular file.",
        )
        .into());
    }
    let backup = Builder::new()
        .prefix(BACKUP_PREFIX)
        .tempfile_in(parent)?
        .into_temp_path();
    let pending = PendingBackup {
        filename: backup
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(tr("备份名无效。", "Invalid backup name."))?
            .into(),
        sha256: file_digest(&File::open(exe)?)?,
    };
    let state_dir = record.parent().ok_or(tr(
        "无法确定更新记录目录。",
        "Could not locate update record directory.",
    ))?;
    fs::create_dir_all(state_dir)?;
    let mut new_record = NamedTempFile::new_in(state_dir)?;
    serde_json::to_writer(&mut new_record, &pending)?;
    new_record.flush()?;
    new_record.as_file().sync_all()?;
    // A second instance cannot overwrite an active transaction's cleanup record.
    let _ = cleanup_at(exe, record);
    // Keep the writer open. A concurrent launch requesting exclusive deletion
    // cannot mistake our still-empty backup reservation for a stale record.
    let record_handle = new_record.persist_noclobber(record).map_err(|_| {
        tr(
            "更新记录正被占用，或无法写入。",
            "Update record is busy or cannot be written.",
        )
    })?;
    let backup = backup.keep()?;
    let new_notices = stage.path().join(NOTICES);
    let install_notices = if had_notices {
        fs::rename(&new_notices, &notices)
    } else {
        move_new(&new_notices, &notices)
    };
    if let Err(e) = install_notices {
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(record);
        return Err(e.into());
    }

    // ReplaceFileW can replace a mapped image. The explicit backup also allows
    // recovery from ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, where the old name is gone.
    let installed = unsafe {
        ReplaceFileW(
            &HSTRING::from(exe),
            &HSTRING::from(stage.path().join(PROGRAM).as_path()),
            &HSTRING::from(backup.as_path()),
            Default::default(),
            None,
            None,
        )
    };
    if let Err(e) = installed {
        let restore_exe = restore_program(exe, &backup, &pending.sha256);
        let restore_notices = if had_notices {
            fs::rename(&old_notices, &notices)
        } else {
            fs::remove_file(&notices)
        };
        if restore_exe.is_err() || restore_notices.is_err() {
            let retained = stage.keep();
            return Err(twinkey_core::localized_format!("更新失败（{e}）。原程序备份位于 {}，声明备份目录为 {}。", "Update failed ({e}). Original executable backup: {}. Notices backup directory: {}.",
                backup.display(),
                retained.display()
            )
            .into());
        }
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(record);
        return Err(e.into());
    }
    drop(record_handle);
    let _ = cleanup_at(exe, record);
    Ok(())
}

fn restore_program(exe: &Path, backup: &Path, expected_hash: &str) -> io::Result<()> {
    if exe.try_exists()? {
        return Ok(());
    }
    if file_digest(&File::open(backup)?)? != expected_hash {
        return Err(io::Error::other(tr(
            "备份与原程序不符。",
            "Backup does not match the original application.",
        )));
    }
    move_new(backup, exe)
}

fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), Default::default()) }
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use zip::write::SimpleFileOptions;

    fn image() -> Vec<u8> {
        let mut image = vec![0; 128];
        image[..2].copy_from_slice(b"MZ");
        image[60..64].copy_from_slice(&64_u32.to_le_bytes());
        image[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        image[88..90].copy_from_slice(&[0x0b, 0x02]);
        image
    }

    fn package(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for &(name, bytes) in files {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn upgrades_a_renamed_portable_binary_and_preserves_siblings() {
        for with_notices in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let archive = dir.join("release.zip");
            let exe = dir.join("我的验证器.exe");
            let record = dir.join("state").join("pending");
            fs::write(&exe, b"old").unwrap();
            fs::write(dir.join("my-notes.txt"), b"keep me").unwrap();
            fs::write(dir.join(PROGRAM), b"other program").unwrap();
            if with_notices {
                fs::write(dir.join(NOTICES), b"old notices").unwrap();
            }
            package(&archive, &[(NOTICES, b"new notices"), (PROGRAM, &image())]);
            install_at(File::open(&archive).unwrap(), &exe, &record).unwrap();
            assert_eq!(fs::read(&exe).unwrap(), image());
            assert_eq!(fs::read(dir.join(NOTICES)).unwrap(), b"new notices");
            assert_eq!(fs::read(dir.join(PROGRAM)).unwrap(), b"other program");
            assert_eq!(fs::read(dir.join("my-notes.txt")).unwrap(), b"keep me");
            assert!(!record.exists());
            assert_eq!(fs::read_dir(dir).unwrap().count(), 6);
        }
    }

    #[test]
    fn retry_after_interruption_preserves_an_unrecognized_backup() {
        for stale_contents in [&b""[..], &b"user replaced this file"[..]] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let exe = dir.join(PROGRAM);
            let archive = dir.join("release.zip");
            let record = dir.join("pending");
            let filename = format!("{BACKUP_PREFIX}Interrupted");
            fs::write(&exe, b"old program").unwrap();
            fs::write(dir.join(&filename), stale_contents).unwrap();
            let stale = PendingBackup {
                filename: filename.clone(),
                sha256: file_digest(&File::open(&exe).unwrap()).unwrap(),
            };
            fs::write(&record, serde_json::to_vec(&stale).unwrap()).unwrap();
            package(&archive, &[(PROGRAM, &image()), (NOTICES, b"new notices")]);
            install_at(File::open(&archive).unwrap(), &exe, &record).unwrap();
            assert_eq!(fs::read(&exe).unwrap(), image());
            assert_eq!(fs::read(dir.join(filename)).unwrap(), stale_contents);
            assert!(!record.exists());
        }
    }

    #[test]
    fn a_locked_binary_restores_the_previous_notices() {
        for with_notices in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let exe = dir.join(PROGRAM);
            let archive = dir.join("release.zip");
            let record = dir.join("pending");
            fs::write(&exe, b"old").unwrap();
            if with_notices {
                fs::write(dir.join(NOTICES), b"old notices").unwrap();
            }
            let _locked = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(&exe)
                .unwrap();
            package(&archive, &[(PROGRAM, &image()), (NOTICES, b"new notices")]);
            assert!(install_at(File::open(&archive).unwrap(), &exe, &record).is_err());
            assert_eq!(fs::read(&exe).unwrap(), b"old");
            assert_eq!(dir.join(NOTICES).exists(), with_notices);
            if with_notices {
                assert_eq!(fs::read(dir.join(NOTICES)).unwrap(), b"old notices");
            }
            assert!(!record.exists());
            assert_eq!(
                fs::read_dir(dir).unwrap().count(),
                2 + usize::from(with_notices)
            );
        }
    }

    #[test]
    fn rejects_invalid_packages_before_changing_the_install() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let exe = dir.join(PROGRAM);
        let archive = dir.join("release.zip");
        let record = dir.join("pending");
        fs::write(&exe, b"old program").unwrap();
        fs::write(dir.join(NOTICES), b"old notices").unwrap();
        for files in [
            vec![(PROGRAM, image())],
            vec![("TwinKey.exe", image()), (NOTICES, b"notices".to_vec())],
            vec![(PROGRAM, image()), ("notices.txt", b"notices".to_vec())],
            vec![(PROGRAM, image()), ("../my-notes.txt", b"wrong".to_vec())],
            vec![(PROGRAM, image()), (NOTICES, vec![])],
            vec![(PROGRAM, vec![0; 100]), (NOTICES, b"notices".to_vec())],
            vec![
                (PROGRAM, image()),
                (NOTICES, b"notices".to_vec()),
                ("extra", vec![0]),
            ],
        ] {
            let borrowed: Vec<_> = files.iter().map(|(n, b)| (*n, &b[..])).collect();
            package(&archive, &borrowed);
            assert!(install_at(File::open(&archive).unwrap(), &exe, &record).is_err());
            assert_eq!(fs::read(&exe).unwrap(), b"old program");
            assert_eq!(fs::read(dir.join(NOTICES)).unwrap(), b"old notices");
        }
    }

    // This test also serves as a disposable child process whose image stays mapped.
    #[test]
    fn mapped_process() {
        if std::env::var_os("TWINKEY_TEST_MAPPED_PROCESS").is_some() {
            io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
        }
    }

    #[test]
    fn replaces_a_running_copy_and_cleans_only_its_recorded_backup_on_relaunch() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let exe = dir.join("fixture.exe");
        let archive = dir.join("release.zip");
        let record = dir.join("pending");
        let sibling = dir.join(format!("{BACKUP_PREFIX}Unrelated"));
        fs::write(&sibling, b"user file").unwrap();
        fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut replacement = fs::read(&exe).unwrap();
        replacement.extend_from_slice(b"TwinKey update fixture");
        package(
            &archive,
            &[(PROGRAM, &replacement), (NOTICES, b"new notices")],
        );
        let mut child = Command::new(&exe)
            .args(["--exact", "update_install::tests::mapped_process"])
            .env("TWINKEY_TEST_MAPPED_PROCESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let installed = install_at(File::open(&archive).unwrap(), &exe, &record);
        let running = child.try_wait().unwrap().is_none();
        let deferred = record.exists();
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        installed.unwrap();
        assert!(running && deferred);
        assert_eq!(fs::read(&exe).unwrap(), replacement);
        assert!(
            Command::new(&exe)
                .args(["--exact", "update_install::tests::mapped_process"])
                .stdout(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        cleanup_at(&exe, &record).unwrap();
        assert!(!record.exists());
        assert_eq!(fs::read(&sibling).unwrap(), b"user file");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
    }
}
