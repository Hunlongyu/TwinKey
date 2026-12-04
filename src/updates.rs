use std::{
    fs::File,
    io::{Read, Seek, Write},
    time::Duration,
};
use twinkey_core::language::text as tr;

use nsh_updater::{Available, Config, Download, Manifest};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::{APP_ID, account::Result, update_install};

const REPOSITORY: &str = "Hunlongyu/TwinKey";
const ZIP_NAME: &str = "TwinKey-windows-x64.zip";
const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

fn config() -> Config {
    let mut source = Config::default();
    source.id = APP_ID.into();
    source.version = env!("CARGO_PKG_VERSION").into();
    source.github = Some(REPOSITORY.into());
    source
}

fn client(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(true)
        .max_redirects(5)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

pub fn check() -> Result<Option<Available>> {
    check_from(&config())
}

fn check_from(source: &Config) -> Result<Option<Available>> {
    let agent = client(Duration::from_secs(30));
    let mut response = agent
        .get(source.manifest_url())
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => tr(
                "发布页暂未提供更新清单，请稍后重试。",
                "Update manifest unavailable. Try again later.",
            ),
            _ => tr(
                "无法连接 GitHub 检查更新，请检查网络后重试。",
                "Could not reach GitHub. Check your connection and try again.",
            ),
        })?;
    let manifest = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_vec()
        .map_err(|_| {
            tr(
                "无法读取完整的更新清单，请重试。",
                "Could not read the entire update manifest. Try again.",
            )
        })?;
    offer(source, &manifest)
}

fn offer(source: &Config, bytes: &[u8]) -> Result<Option<Available>> {
    // NSH permits apps to change their id. TwinKey only accepts its own stable releases.
    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|_| tr("更新清单格式无效。", "Invalid update manifest."))?;
    if manifest.id != APP_ID {
        return Err(tr(
            "这份更新清单不属于 TwinKey。",
            "This update manifest is for a different application.",
        )
        .into());
    }
    let platform = nsh_updater::platform();
    if !manifest.platforms.contains_key(&platform) {
        return Err(tr(
            "这个版本没有提供适用于当前系统的更新包。",
            "No update package is available for this system.",
        )
        .into());
    }
    let found = source.check(bytes, None, &platform).map_err(|_| {
        tr(
            "更新清单中的版本或下载信息无效。",
            "Invalid version or download information in update manifest.",
        )
    })?;
    if let Some(update) = &found {
        let expected = format!(
            "https://github.com/{REPOSITORY}/releases/download/v{}/{ZIP_NAME}",
            update.version
        );
        if update.url != expected || update.version.contains(['-', '+']) {
            return Err(tr(
                "更新清单中的下载地址与 TwinKey 正式版本不符。",
                "Download URL does not match an official TwinKey release.",
            )
            .into());
        }
        if !update
            .sha256
            .as_ref()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            || !matches!(update.size, Some(1..=MAX_ARCHIVE_BYTES))
        {
            return Err(tr(
                "更新包大小或 SHA-256 校验信息无效。",
                "Invalid update package size or SHA-256 metadata.",
            )
            .into());
        }
    }
    Ok(found)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Connecting,
    Downloading { received: u64, total: u64 },
    Verifying,
    Installing,
}

pub fn install(update: &Available, mut report: impl FnMut(Progress)) -> Result<()> {
    let archive = download(update, &mut report)?;
    report(Progress::Installing);
    update_install::install(archive)
}

fn download(update: &Available, report: impl FnMut(Progress)) -> Result<File> {
    let agent = client(Duration::from_secs(600));
    let mut response = agent.get(&update.url).call().map_err(|_| {
        tr(
            "下载更新失败，请检查网络后重试。",
            "Update download failed. Check your connection and try again.",
        )
    })?;
    let mut archive = tempfile::tempfile().map_err(|_| {
        tr(
            "无法创建更新包临时文件。",
            "Could not create a temporary update file.",
        )
    })?;
    verify_copy(
        response.body_mut().as_reader(),
        &mut archive,
        update,
        report,
    )?;
    archive.rewind().map_err(|_| {
        tr(
            "无法读取已校验的更新包。",
            "Could not read verified update package.",
        )
    })?;
    Ok(archive)
}

fn verify_copy(
    mut input: impl Read,
    mut output: impl Write,
    update: &Available,
    mut report: impl FnMut(Progress),
) -> Result<()> {
    let digest = update
        .sha256
        .as_deref()
        .ok_or(tr("缺少更新包校验值。", "Missing update checksum."))?;
    let size = update
        .size
        .filter(|n| (1..=MAX_ARCHIVE_BYTES).contains(n))
        .ok_or(tr("更新包大小无效。", "Invalid update package size."))?;
    let mut download = Download::new(digest, Some(size));
    let mut received = 0;
    let mut chunk = [0u8; 32 * 1024];
    loop {
        report(Progress::Downloading {
            received,
            total: size,
        });
        let n = input.read(&mut chunk).map_err(|_| {
            tr(
                "更新包下载中断，请重试。",
                "Update download interrupted. Try again.",
            )
        })?;
        if n == 0 {
            break;
        }
        received = download.update(&chunk[..n]).map_err(|_| {
            tr(
                "下载内容超过更新清单声明的大小。",
                "Download exceeds the size in the update manifest.",
            )
        })?;
        output.write_all(&chunk[..n]).map_err(|_| {
            tr(
                "无法写入更新包，请检查可用磁盘空间。",
                "Could not write update package. Check available disk space.",
            )
        })?;
    }
    if received == size {
        report(Progress::Verifying);
    }
    download.finish().map_err(|_| {
        tr(
            "更新包的大小或 SHA-256 不匹配，已终止安装。",
            "Update size or SHA-256 mismatch. Installation stopped.",
        )
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn manifest(version: &str) -> Value {
        json!({
            "id": APP_ID, "version": version,
            "platforms": {"windows-x86_64": {
                "url": format!("https://github.com/{REPOSITORY}/releases/download/v{version}/{ZIP_NAME}"),
                "size": 5, "sha256": nsh_updater::sha256(b"ready")
            }}
        })
    }

    fn read_offer(manifest: Value) -> Result<Option<Available>> {
        let mut source = config();
        source.version = "1.2.0".into();
        offer(&source, &serde_json::to_vec(&manifest).unwrap())
    }

    #[test]
    fn offers_only_newer_stable_versions_of_twinkey() {
        assert!(read_offer(manifest("1.2.1")).unwrap().is_some());
        for version in ["1.2.0", "1.1.9"] {
            assert!(read_offer(manifest(version)).unwrap().is_none());
        }
        assert!(read_offer(manifest("1.3.0-beta.1")).is_err());
        let mut other = manifest("1.2.1");
        other["id"] = json!("example.other");
        assert!(read_offer(other).is_err());
        let mut unsupported = manifest("1.2.1");
        unsupported["platforms"] = json!({});
        assert!(read_offer(unsupported).is_err());
    }

    #[test]
    fn rejects_unpinned_assets_and_invalid_integrity_fields() {
        for (key, value) in [
            ("url", json!("https://example.org/TwinKey-windows-x64.zip")),
            ("url", json!(ZIP_NAME)),
            ("sha256", Value::Null),
            ("sha256", json!("bad")),
            ("size", Value::Null),
            ("size", json!(0)),
            ("size", json!(MAX_ARCHIVE_BYTES + 1)),
        ] {
            let mut bad = manifest("1.2.1");
            bad["platforms"]["windows-x86_64"][key] = value;
            assert!(read_offer(bad).is_err(), "{key}");
        }
    }

    #[test]
    fn accepts_only_the_complete_verified_download() {
        let update = read_offer(manifest("1.2.1")).unwrap().unwrap();
        let mut out = Vec::new();
        verify_copy(&b"ready"[..], &mut out, &update, |_| {}).unwrap();
        assert_eq!(out, b"ready");
        for bytes in [&b"oops!"[..], b"cut", b"longer"] {
            assert!(verify_copy(bytes, Vec::new(), &update, |_| {}).is_err());
        }
    }

    #[test]
    fn progress_counts_only_written_bytes_before_verification() {
        let update = read_offer(manifest("1.2.1")).unwrap().unwrap();
        let mut events = Vec::new();
        let input = (&b"re"[..]).chain(&b"ady"[..]);
        verify_copy(input, Vec::new(), &update, |p| events.push(p)).unwrap();
        let downloaded = |received| Progress::Downloading { received, total: 5 };
        assert_eq!(
            events,
            [
                downloaded(0),
                downloaded(2),
                downloaded(5),
                Progress::Verifying
            ]
        );

        events.clear();
        assert!(verify_copy(&b"cut"[..], Vec::new(), &update, |p| events.push(p)).is_err());
        assert_eq!(events, [downloaded(0), downloaded(3)]);

        events.clear();
        let mut full_disk = [0u8; 0];
        assert!(
            verify_copy(&b"ready"[..], &mut full_disk[..], &update, |p| events
                .push(p))
            .is_err()
        );
        assert_eq!(events, [downloaded(0)]);
    }

    #[test]
    #[ignore = "requires the current version to be published on GitHub"]
    fn check_and_download_published_version() {
        assert!(check().unwrap().is_none());
        let mut older = config();
        older.version = "0.0.0".into();
        let update = check_from(&older)
            .unwrap()
            .expect("published Windows update");
        assert_eq!(update.version, env!("CARGO_PKG_VERSION"));
        let mut written = 0;
        let file = download(&update, |progress| {
            if let Progress::Downloading { received, total } = progress {
                assert_eq!(Some(total), update.size);
                assert!((written..=total).contains(&received));
                written = received;
            }
        })
        .unwrap();
        assert_eq!(Some(written), update.size);
        let mut zip = zip::ZipArchive::new(file).unwrap();
        assert_eq!(zip.len(), 2);
        assert!(zip.by_name("twinkey.exe").unwrap().size() > 0);
        assert!(zip.by_name("THIRD-PARTY-NOTICES.txt").unwrap().size() > 0);
    }
}
