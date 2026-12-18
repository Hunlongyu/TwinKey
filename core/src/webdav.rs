use crate::language::text as tr;
use crate::{
    account::{Account, Result},
    vault::{self, Key},
};
use data_encoding::{BASE64, HEXLOWER};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use ureq::{
    http::{HeaderValue, Request, Response, request::Builder},
    tls::{RootCerts, TlsConfig, TlsProvider},
};
use url::Url;
use zeroize::{ZeroizeOnDrop, Zeroizing};

const KEY_FILE: &str = "twinkey-key.twinkey";
const FOLDER: &str = "TwinKey";
const DAV: &str = "DAV:";

#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Config {
    pub directory: String,
    username: String,
    password: String,
    backup_password: String,
}

impl Config {
    pub fn new(
        address: &str,
        username: &str,
        password: &str,
        backup_password: &str,
    ) -> Result<Self> {
        let mut url = Url::parse(address.trim()).map_err(|_| {
            tr(
                "请输入完整的 WebDAV 服务地址。",
                "Enter the full WebDAV server address.",
            )
        })?;
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(name)) => name == "localhost",
            None => false,
        };
        if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                tr("请使用 HTTPS 服务地址，凭据请填在单独的输入框中。本机服务也可使用 HTTP。", "Use HTTPS and enter credentials in separate fields. Local servers can also use HTTP.").into(),
            );
        }
        let has_folder = url.path().trim_end_matches('/').rsplit('/').next() == Some(FOLDER);
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| tr("服务地址无效。", "Invalid server address."))?;
            segments.pop_if_empty();
            if !has_folder {
                segments.push(FOLDER);
            }
            segments.push("");
        }
        let username = username.trim();
        if username.contains(':') || (username.is_empty() && !password.is_empty()) {
            return Err(tr(
                "请填写有效的 WebDAV 用户名。",
                "Enter a valid WebDAV username.",
            )
            .into());
        }
        vault::validate_backup_password(backup_password)?;
        Ok(Self {
            directory: url.into(),
            username: username.into(),
            password: password.into(),
            backup_password: backup_password.into(),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Batch {
    pub id: [u8; 16],
    pub accounts: Vec<u64>,
}

impl Batch {
    pub fn new(accounts: Vec<u64>) -> Result<Self> {
        Ok(Self {
            id: vault::random()?,
            accounts,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Backup {
    pub config: Config,
    pub pending: Vec<Batch>,
}

impl Backup {
    pub fn start(config: Config, accounts: &[Account]) -> Result<Self> {
        Ok(Self {
            config,
            pending: vec![Batch::new(accounts.iter().map(|a| a.id).collect())?],
        })
    }

    pub fn track(&mut self, old: &[Account], next: &[Account], enqueue: bool) -> Result<()> {
        if enqueue {
            let previous: HashMap<_, _> = old.iter().map(|a| (a.id, &a.icon)).collect();
            let changed: Vec<_> = next
                .iter()
                .filter(|a| previous.get(&a.id).copied() != Some(&a.icon))
                .map(|a| a.id)
                .collect();
            if !changed.is_empty() {
                self.pending.push(Batch::new(changed)?);
            }
        }
        if next.len() < old.len() {
            let live: HashSet<_> = next.iter().map(|a| a.id).collect();
            for batch in &mut self.pending {
                batch.accounts.retain(|id| live.contains(id));
            }
            self.pending.retain(|b| !b.accounts.is_empty());
        }
        Ok(())
    }

    pub fn next(&self, accounts: &[Account]) -> Option<(Config, [u8; 16], Vec<Account>)> {
        let batch = self.pending.first()?;
        let ids: HashSet<_> = batch.accounts.iter().copied().collect();
        Some((
            self.config.clone(),
            batch.id,
            accounts
                .iter()
                .filter(|a| ids.contains(&a.id))
                .cloned()
                .collect(),
        ))
    }

    pub fn acknowledge(&mut self, id: [u8; 16]) -> bool {
        if self.pending.first().is_some_and(|b| b.id == id) {
            self.pending.remove(0);
            return true;
        }
        false
    }
}

struct Remote<'a> {
    config: &'a Config,
    agent: ureq::Agent,
}

impl<'a> Remote<'a> {
    fn new(config: &'a Config) -> Self {
        #[cfg(windows)]
        let provider = TlsProvider::NativeTls;
        #[cfg(not(windows))]
        let provider = TlsProvider::Rustls;
        let mut builder = ureq::Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(provider)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .allow_non_standard_methods(true)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)));
        // Plain HTTP is accepted only for loopback. Keep those credentials on this machine.
        if config.directory.starts_with("http:") {
            builder = builder.proxy(None);
        }
        let agent = builder.build().new_agent();
        Self { config, agent }
    }

    fn request(&self, method: &str, filename: &str) -> Result<Builder> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{filename}", self.config.directory));
        if !self.config.username.is_empty() {
            let pair = Zeroizing::new(format!("{}:{}", self.config.username, self.config.password));
            let mut auth = Zeroizing::new(String::from("Basic "));
            BASE64.encode_append(pair.as_bytes(), &mut auth);
            let mut value = HeaderValue::from_str(&auth)
                .map_err(|_| tr("WebDAV 凭据无效。", "Invalid WebDAV credentials."))?;
            value.set_sensitive(true);
            request = request.header("Authorization", value);
        }
        Ok(request)
    }

    fn send(&self, request: Builder, body: impl ureq::AsSendBody) -> Result<Response<ureq::Body>> {
        self.agent
            .run(request.body(body).map_err(|_| tr("WebDAV 请求地址无效。", "Invalid WebDAV request address."))?)
            .map_err(|_| tr("无法连接 WebDAV，请检查网络、地址和服务器证书。", "Could not reach WebDAV. Check your connection, address and server certificate.").into())
    }

    fn get(&self, name: &str, limit: u64) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let mut response = self.send(self.request("GET", name)?, ())?;
        match response.status().as_u16() {
            200 => response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map(|data| Some(Zeroizing::new(data)))
                .map_err(|_| {
                    tr(
                        "备份文件过大或下载中断。",
                        "Backup too large or download interrupted.",
                    )
                    .into()
                }),
            _ if missing_path(&mut response) => Ok(None),
            status => Err(status_error(tr("读取备份文件", "read backup file"), status)),
        }
    }

    // A partial PUT never appears in a restore. MOVE with Overwrite: F also arbitrates
    // concurrent initialization on servers that ignore conditional headers on PUT.
    fn create(&self, name: &str, bytes: &[u8]) -> Result<bool> {
        // Nutstore excludes .part files from sync. Keep staging outside the .twinkey set.
        let staging = format!(
            "twinkey-{}.upload",
            HEXLOWER.encode(&vault::random::<16>()?)
        );
        let req = self
            .request("PUT", &staging)?
            .header("If-None-Match", "*")
            .header("Content-Type", "application/octet-stream");
        let result = match self.send(req, bytes).map(|res| res.status().as_u16()) {
            Ok(200 | 201 | 204) => {
                let publish = self
                    .request("MOVE", &staging)?
                    .header("Destination", format!("{}{name}", self.config.directory))
                    .header("Overwrite", "F");
                self.send(publish, ())
                    .and_then(|response| match response.status().as_u16() {
                        201 | 204 => Ok(true),
                        412 => Ok(false),
                        status => Err(status_error(
                            tr("重命名备份文件", "rename backup file"),
                            status,
                        )),
                    })
            }
            // This staging name belongs to another upload.
            Ok(412) => {
                return Err(tr(
                    "临时备份文件重名，请重试。",
                    "Temporary backup filename conflict. Try again.",
                )
                .into());
            }
            Ok(status) => Err(status_error(
                tr("上传临时文件", "upload temporary file"),
                status,
            )),
            Err(e) => Err(e),
        };
        if !matches!(result, Ok(true)) {
            let _ = self.send(self.request("DELETE", &staging)?, ());
        }
        result
    }

    fn list(&self, create_directory: bool) -> Result<BTreeSet<String>> {
        let propfind = || {
            let req = self
                .request("PROPFIND", "")?
                .header("Depth", "1")
                .header("Content-Type", "application/xml; charset=utf-8");
            self.send(
                req,
                r#"<propfind xmlns="DAV:"><prop><resourcetype/></prop></propfind>"#,
            )
        };
        let mut response = propfind()?;
        if create_directory && missing_path(&mut response) {
            let created = self.send(self.request("MKCOL", "")?, ())?;
            // Another client may have created it since PROPFIND. Verify by listing again.
            match created.status().as_u16() {
                201 | 405 => response = propfind()?,
                status => {
                    return Err(status_error(
                        tr("创建备份目录", "create backup directory"),
                        status,
                    ));
                }
            }
        }
        if response.status() != 207 {
            return Err(status_error(
                tr("读取备份目录", "read backup directory"),
                response.status().as_u16(),
            ));
        }
        let xml = response
            .body_mut()
            .with_config()
            .limit(vault::LIMIT)
            .read_to_string()
            .map_err(|_| {
                tr(
                    "无法读取完整的 WebDAV 目录。",
                    "Could not read the complete WebDAV directory.",
                )
            })?;
        list_backup_files(&self.config.directory, &xml)
    }

    fn key(&self, create: bool) -> Result<Key> {
        let mut header = self.get(KEY_FILE, 1024)?;
        if header.is_none() && create {
            // Never initialize over orphaned batches. Another client may initialize concurrently.
            if self.list(true)?.is_empty() {
                let key = Key::create(&self.config.backup_password)?;
                if self.create(KEY_FILE, &key.seal(&[])?)? {
                    return Ok(key);
                }
            }
            header = self.get(KEY_FILE, 1024)?;
        }
        let mut header = header.ok_or(tr(
            "在此 WebDAV 地址下找不到 TwinKey 备份，请核对服务地址。",
            "No TwinKey backups found at this WebDAV address. Check the server address.",
        ))?;
        let key = Key::from_header(&header, &self.config.backup_password)?;
        if !key.open(&mut header)?.is_empty() {
            return Err(tr("WebDAV 备份标识文件无效。", "Invalid WebDAV backup marker.").into());
        }
        Ok(key)
    }

    fn read_batch(&self, name: &str, key: &Key) -> Result<Vec<Account>> {
        let mut bytes = self.get(name, vault::LIMIT)?.ok_or(tr(
            "备份文件已移除，请检查远端目录后重试。",
            "Backup removed. Check the remote directory and try again.",
        ))?;
        key.open(&mut bytes)
    }
}

fn missing_path(response: &mut Response<ureq::Body>) -> bool {
    // Nutstore returns 409 for a file whose parent directory is missing.
    // Other conflicts must not trigger initialization of a new backup.
    if response.status() != 409 {
        return response.status() == 404;
    }
    let Ok(xml) = response
        .body_mut()
        .with_config()
        .limit(16 * 1024)
        .read_to_string()
    else {
        return false;
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return false;
    };
    let error = doc.root_element();
    error.has_tag_name((DAV, "error"))
        && error.children().any(|node| {
            node.has_tag_name("exception")
                && node.text().map(str::trim) == Some("AncestorsNotFound")
        })
}

fn status_error(action: &str, status: u16) -> String {
    match status {
        401 | 403 => tr(
            "WebDAV 拒绝访问，请检查用户名、密码和目录权限。",
            "WebDAV access denied. Check your username, password and directory permissions.",
        )
        .into(),
        404 | 409 => crate::localized_format!(
            "WebDAV {action}失败（HTTP {status}），请核对服务地址和目录权限。",
            "WebDAV operation failed: {action} (HTTP {status}). Check the address and directory permissions."
        ),
        507 => tr("WebDAV 空间不足。", "Insufficient WebDAV storage.").into(),
        _ => crate::localized_format!(
            "WebDAV {action}失败（HTTP {status}），请检查目录地址及服务器设置。",
            "WebDAV operation failed: {action} (HTTP {status}). Check the directory address and server settings."
        ),
    }
}

fn list_backup_files(directory: &str, xml: &str) -> Result<BTreeSet<String>> {
    let invalid = tr(
        "WebDAV 返回的目录列表无效。",
        "Invalid WebDAV directory listing.",
    );
    let base = Url::parse(directory).map_err(|_| invalid)?;
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 250_000,
            ..Default::default()
        },
    )
    .map_err(|_| invalid)?;
    let root = doc.root_element();
    if !root.has_tag_name((DAV, "multistatus")) {
        return Err(invalid.into());
    }
    let mut names = BTreeSet::new();
    for response in root
        .children()
        .filter(|n| n.has_tag_name((DAV, "response")))
    {
        let href = response
            .children()
            .find(|n| n.has_tag_name((DAV, "href")))
            .and_then(|n| n.text())
            .ok_or(invalid)?;
        let url = base.join(href.trim()).map_err(|_| invalid)?;
        // Issue requests only for validated filenames directly under the configured collection.
        let Some(name) = url.as_str().strip_prefix(base.as_str()) else {
            continue;
        };
        if let Some(status) = response
            .children()
            .find(|n| n.has_tag_name((DAV, "status")))
        {
            let code = status
                .text()
                .and_then(|s| s.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or(invalid)?;
            if !(200..300).contains(&code) {
                return Err(status_error(
                    tr("读取备份目录", "read backup directory"),
                    code,
                ));
            }
        }
        let batch = name
            .strip_prefix("twinkey-")
            .and_then(|s| s.strip_suffix(".twinkey"))
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()));
        if name == KEY_FILE || batch {
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

pub fn upload(config: &Config, id: [u8; 16], accounts: &[Account]) -> Result<()> {
    let remote = Remote::new(config);
    let key = remote.key(true)?;
    if !accounts.is_empty() {
        let name = format!("twinkey-{}.twinkey", HEXLOWER.encode(&id));
        if !remote.create(&name, &key.seal(accounts)?)? {
            let saved = remote.read_batch(&name, &key)?;
            if !accounts
                .iter()
                .all(|a| saved.iter().any(|b| a.same_token(b)))
            {
                return Err(tr(
                    "远端已有同名备份且内容不同。",
                    "A remote backup with this name has different contents.",
                )
                .into());
            }
        }
    }
    Ok(())
}

pub fn restore(config: &Config, cancelled: &AtomicBool) -> Result<Vec<Account>> {
    let remote = Remote::new(config);
    let key = remote.key(false)?;
    let mut files = remote.list(false)?;
    if !files.remove(KEY_FILE) {
        return Err(tr(
            "WebDAV 目录列表不完整，请检查目录地址及读取权限。",
            "Incomplete WebDAV directory listing. Check the address and read permissions.",
        )
        .into());
    }
    let mut accounts = Vec::<Account>::new();
    for name in files {
        if cancelled.load(Ordering::Relaxed) {
            return Err(tr(
                "账户库已锁定，恢复已取消。",
                "Vault locked. Restore canceled.",
            )
            .into());
        }
        for a in remote.read_batch(&name, &key)? {
            if let Some(existing) = accounts.iter_mut().find(|b| a.same_token(b)) {
                existing.icon.merge(&a.icon);
            } else {
                if accounts.len() == vault::MAX_ACCOUNTS {
                    return Err(tr(
                        "远端备份的账户数量超过本地上限。",
                        "Remote backup exceeds the local account limit.",
                    )
                    .into());
                }
                accounts.push(a);
            }
        }
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_direct_batch_files_and_safe_directory_addresses() {
        let base = "https://host/dav/";
        assert!(Config::new(base, "", "", "备份测试123").is_err());
        let name = "twinkey-0123456789abcdef0123456789abcdef.twinkey";
        let mut xml = String::from(r#"<multistatus xmlns="DAV:">"#);
        for href in [
            format!("/dav/{name}"),
            name.replace(".twinkey", ".upload"),
            name.replace(".twinkey", ".part"),
            format!("https://other/dav/{name}"),
            format!("sub/{name}"),
            "../elsewhere".into(),
            KEY_FILE.into(),
        ] {
            xml.push_str(&format!("<response><href>{href}</href></response>"));
        }
        xml.push_str("</multistatus>");
        assert_eq!(
            list_backup_files(base, &xml).unwrap(),
            BTreeSet::from([KEY_FILE.into(), name.into()])
        );
        assert!(list_backup_files(base, "<html/>").is_err());
        assert!(list_backup_files(base, r#"<multistatus xmlns="DAV:" xmlns="DAV:"/>"#).is_err());
        for addr in [
            "https://user:pass@host/dav",
            "http://example.com",
            "file:///tmp",
            "https://host/dav?token=secret",
        ] {
            assert!(Config::new(addr, "", "", "1234567890").is_err());
        }
    }

    #[test]
    fn appends_one_backup_directory_to_the_given_service_address() {
        for (address, expected) in [
            ("https://host", "https://host/TwinKey/"),
            ("https://host/dav", "https://host/dav/TwinKey/"),
            ("https://host/dav/", "https://host/dav/TwinKey/"),
            ("https://host/dav/TwinKey", "https://host/dav/TwinKey/"),
            ("https://host/dav/TwinKey/", "https://host/dav/TwinKey/"),
            (
                "https://host/user%20files/dav",
                "https://host/user%20files/dav/TwinKey/",
            ),
        ] {
            assert_eq!(
                Config::new(address, "", "", "test password")
                    .unwrap()
                    .directory,
                expected
            );
        }
    }
}
