use crate::account::{Account, Result};
use crate::external_backup;
use crate::language::text as tr;
use argon2::{Algorithm, Argon2, Block, Params, Version};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    num::NonZeroU32,
    path::Path,
};
use zeroize::Zeroizing;

const BACKUP_MAGIC: &[u8; 8] = b"TWINKEY1";
pub const LIMIT: u64 = 8 * 1024 * 1024;
const ITERATIONS: u32 = 600_000;
pub const LOCAL_PASSWORD_HINT: &str = "至少 6 个字符";
pub const BACKUP_PASSWORD_HINT: &str = "至少 8 个字符";
pub const MAX_ACCOUNTS: usize = 2000;
pub struct Key {
    salt: [u8; 16],
    bytes: Zeroizing<[u8; 32]>,
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    SystemRandom::new().fill(&mut out).map_err(|_| {
        tr(
            "系统随机数不可用。",
            "System random number generator unavailable.",
        )
    })?;
    Ok(out)
}

pub fn validate_local_password(password: &str) -> Result<()> {
    if password.trim().chars().count() < 6 {
        return Err(crate::localized_format!(
            "账户库密码{LOCAL_PASSWORD_HINT}。",
            "Use at least 6 characters for your vault password."
        ));
    }
    Ok(())
}

pub fn validate_backup_password(password: &str) -> Result<()> {
    if password.chars().count() < 8 {
        return Err(crate::localized_format!(
            "备份密码{BACKUP_PASSWORD_HINT}。",
            "Use at least 8 characters for your backup password."
        ));
    }
    Ok(())
}

impl Key {
    fn derive(password: &str, salt: [u8; 16]) -> Self {
        let mut bytes = Zeroizing::new([0; 32]);
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(ITERATIONS).unwrap(),
            &salt,
            password.as_bytes(),
            &mut *bytes,
        );
        Self { salt, bytes }
    }
    pub fn create(password: &str) -> Result<Self> {
        validate_backup_password(password)?;
        Ok(Self::derive(password, random()?))
    }
    fn cipher(&self) -> aead::LessSafeKey {
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &*self.bytes).unwrap())
    }
    pub fn seal(&self, accounts: &[Account]) -> Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let mut data = Zeroizing::new(
            serde_json::to_vec(accounts)
                .map_err(|_| tr("账户编码失败。", "Could not encode account."))?,
        );
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(BACKUP_MAGIC),
                &mut *data,
            )
            .map_err(|_| tr("加密失败。", "Encryption failed."))?;
        let mut out = Vec::new();
        out.extend(BACKUP_MAGIC);
        out.extend(self.salt);
        out.extend(nonce);
        out.extend_from_slice(&data);
        if out.len() as u64 > LIMIT {
            return Err(tr("账户库超过 8 MiB。", "Vault exceeds 8 MiB.").into());
        }
        Ok(out)
    }
}

fn read_limited_file(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| {
            tr(
                "无法读取文件，请检查文件权限。",
                "Could not read file. Check file permissions.",
            )
        })?;
    if bytes.len() as u64 > LIMIT {
        return Err(tr("文件超过 8 MiB。", "File exceeds 8 MiB.").into());
    }
    Ok(bytes)
}

pub fn read_backup(path: &Path, password: &str) -> Result<Vec<Account>> {
    read_backup_bytes(&mut read_limited_file(path)?, password)
}

pub fn read_backup_bytes(bytes: &mut [u8], password: &str) -> Result<Vec<Account>> {
    if bytes.len() as u64 > LIMIT {
        return Err(tr("文件超过 8 MiB。", "File exceeds 8 MiB.").into());
    }
    if bytes.starts_with(external_backup::GUARD_MAGIC) {
        external_backup::open_guard(&mut bytes[external_backup::GUARD_MAGIC.len()..], password)
    } else if bytes.starts_with(external_backup::STRATUM_MAGIC) {
        external_backup::open_stratum(&mut bytes[external_backup::STRATUM_MAGIC.len()..], password)
    } else if bytes.starts_with(b"AuthenticatorPro") {
        Err(
            tr("这是旧版 Authenticator Pro 加密备份。请用 Stratum 恢复后重新导出为当前加密格式。", "Legacy Authenticator Pro backup. Restore in Stratum and export in its current encrypted format.")
                .into(),
        )
    } else if bytes.starts_with(BACKUP_MAGIC) {
        Key::from_header(bytes, password)?.open(bytes)
    } else {
        let json = bytes
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(bytes)
            .trim_ascii_start();
        if json.starts_with(b"{") {
            return external_backup::twofas::open(json, password);
        }
        Err(tr(
            "无法识别备份格式。请选择 TwinKey、2FAGuard、Stratum 或 2FAS Auth 备份。",
            "Unrecognized backup format. Select a TwinKey, 2FAGuard, Stratum or 2FAS Auth backup.",
        )
        .into())
    }
}

pub fn read_uri_list(path: &Path) -> Result<Vec<Account>> {
    let bytes = read_limited_file(path)?;
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).map_err(
        |_| {
            tr(
                "账户文本需要使用 UTF-8 编码。",
                "Account list must be UTF-8 encoded.",
            )
        },
    )?;
    let mut accounts = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if accounts.len() == MAX_ACCOUNTS {
            return Err(crate::localized_format!(
                "单次最多导入 {MAX_ACCOUNTS} 个账户。",
                "Import up to {MAX_ACCOUNTS} accounts at a time."
            ));
        }
        let number = index + 1;
        let account = Account::from_uri(line)
            .map_err(|e| crate::localized_format!("第 {number} 行：{e}", "Line {number}: {e}"))?;
        // 2FAGuard exports Steam Guard using the same URI scheme as numeric TOTP.
        if account.issuer.eq_ignore_ascii_case("Steam") {
            return Err(crate::localized_format!(
                "第 {number} 行的 Steam Guard 五字符验证码暂不支持。",
                "Line {number}: five-character Steam Guard codes are unsupported."
            ));
        }
        accounts.push(account);
    }
    if accounts.is_empty() {
        return Err(tr(
            "账户文本为空。请每行填写一条 TOTP 账户链接。",
            "Empty account list. Enter one TOTP account link per line.",
        )
        .into());
    }
    Ok(accounts)
}

impl Key {
    pub fn from_header(bytes: &[u8], password: &str) -> Result<Self> {
        if bytes.len() < 52 || !bytes.starts_with(BACKUP_MAGIC) {
            return Err(tr(
                "TwinKey 加密备份格式无效。",
                "Invalid TwinKey encrypted backup.",
            )
            .into());
        }
        Ok(Self::derive(password, bytes[8..24].try_into().unwrap()))
    }
    pub fn open(&self, bytes: &mut [u8]) -> Result<Vec<Account>> {
        if bytes.len() < 52 || !bytes.starts_with(BACKUP_MAGIC) || bytes[8..24] != self.salt {
            return Err(tr(
                "备份格式或加密密钥不匹配。",
                "Backup format or encryption key mismatch.",
            )
            .into());
        }
        let nonce = aead::Nonce::assume_unique_for_key(bytes[24..36].try_into().unwrap());
        let plain = self
            .cipher()
            .open_in_place(nonce, aead::Aad::from(BACKUP_MAGIC), &mut bytes[36..])
            .map_err(|_| {
                tr(
                    "密码不正确，或文件已损坏。",
                    "Incorrect password or damaged file.",
                )
                .to_owned()
            })?;
        decode_accounts(plain)
    }
}

fn decode_accounts(plain: &[u8]) -> Result<Vec<Account>> {
    let accounts: Vec<Account> = serde_json::from_slice(plain)
        .map_err(|_| tr("账户文件结构无效。", "Invalid account file structure."))?;
    validate_accounts(&accounts)?;
    Ok(accounts)
}

pub fn validate_accounts(accounts: &[Account]) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err(tr("账户数量超过上限。", "Account limit exceeded.").into());
    }
    let mut ids = HashSet::new();
    for a in accounts {
        a.validate()?;
        if !ids.insert(a.id) {
            return Err(tr(
                "账户文件含重复编号。",
                "Account file contains duplicate IDs.",
            )
            .into());
        }
    }
    Ok(())
}

pub fn write(path: &Path, key: &Key, accounts: &[Account], new_only: bool) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err(tr(
            "单个账户库最多保存 2000 个账户。",
            "A vault can hold up to 2,000 accounts.",
        )
        .into());
    }
    let bytes = key.seal(accounts)?;
    persist(path, &bytes, new_only)
}

pub fn argon2id_key(
    password: &str,
    salt: &[u8; 16],
    memory_kib: u32,
    lanes: u32,
) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(memory_kib, 3, lanes, Some(32)).expect("fixed vault parameters");
    let mut memory = Zeroizing::new(vec![Block::new(); params.block_count()]);
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(password.as_bytes(), salt, &mut *key, &mut *memory)
        .map_err(|_| {
            tr(
                "无法从密码派生密钥。",
                "Could not derive key from password.",
            )
        })?;
    Ok(key)
}

pub fn persist(path: &Path, bytes: &[u8], new_only: bool) -> Result<()> {
    let dir = path
        .parent()
        .ok_or(tr("文件路径无效。", "Invalid file path."))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|_| tr("无法写入目录。", "Could not write to directory."))?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| {
            tr(
                "保存失败，请检查磁盘空间。",
                "Could not save. Check available disk space.",
            )
        })?;
    if new_only {
        tmp.persist_noclobber(path)
    } else {
        tmp.persist(path)
    }
    .map_err(|_| {
        tr(
            "保存失败，文件可能已存在、被占用或没有写入权限。",
            "Could not save. The file may already exist, be in use or be read-only.",
        )
    })?;
    Ok(())
}
