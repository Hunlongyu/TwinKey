use crate::account::{Account, Result};
use crate::external_backup;
use crate::system_auth::{self, Binding, Challenge};
use crate::webdav;
use argon2::{Algorithm, Argon2, Block, Params, Version};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const BACKUP_MAGIC: &[u8; 8] = b"TWINKEY1";
const LOCAL_MAGIC: &[u8; 8] = b"TWINKEY3";
const HELLO_BINDING: u8 = 1;
const PASSWORD_BINDING: u8 = 2;
pub(crate) const LIMIT: u64 = 8 * 1024 * 1024;
const ITERATIONS: u32 = 600_000;
pub const MAX_ACCOUNTS: usize = 2000;
pub struct Key {
    salt: [u8; 16],
    bytes: Zeroizing<[u8; 32]>,
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| "系统随机数不可用。")?;
    Ok(out)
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
        if password.chars().count() < 10 {
            return Err("备份密码至少需要 10 个字符。".into());
        }
        Ok(Self::derive(password, random()?))
    }
    fn cipher(&self) -> aead::LessSafeKey {
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &*self.bytes).unwrap())
    }
    pub(crate) fn seal(&self, accounts: &[Account]) -> Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let mut data = Zeroizing::new(serde_json::to_vec(accounts).map_err(|_| "账户编码失败。")?);
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(BACKUP_MAGIC),
                &mut *data,
            )
            .map_err(|_| "加密失败。")?;
        let mut out = Vec::new();
        out.extend(BACKUP_MAGIC);
        out.extend(self.salt);
        out.extend(nonce);
        out.extend_from_slice(&data);
        if out.len() as u64 > LIMIT {
            return Err("账户库超过 8 MiB。".into());
        }
        Ok(out)
    }
}

fn read_limited_file(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| "无法读取文件，请检查文件权限。")?;
    if bytes.len() as u64 > LIMIT {
        return Err("文件超过 8 MiB。".into());
    }
    Ok(bytes)
}

pub fn read_backup(path: &Path, password: &str) -> Result<Vec<Account>> {
    let mut bytes = read_limited_file(path)?;
    if bytes.starts_with(external_backup::GUARD_MAGIC) {
        external_backup::open_guard(&mut bytes[external_backup::GUARD_MAGIC.len()..], password)
    } else if bytes.starts_with(external_backup::STRATUM_MAGIC) {
        external_backup::open_stratum(&mut bytes[external_backup::STRATUM_MAGIC.len()..], password)
    } else if bytes.starts_with(b"AuthenticatorPro") {
        Err(
            "这是旧版 Authenticator Pro 加密备份。请用 Stratum 恢复后重新导出为当前加密格式。"
                .into(),
        )
    } else if bytes.starts_with(BACKUP_MAGIC) {
        Key::from_header(&bytes, password)?.open(&mut bytes)
    } else {
        let json = bytes
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(&bytes)
            .trim_ascii_start();
        if json.starts_with(b"{") {
            return external_backup::twofas::open(json, password);
        }
        Err("无法识别备份格式。请选择 TwinKey、2FAGuard、Stratum 或 2FAS Auth 备份。".into())
    }
}

pub fn read_uri_list(path: &Path) -> Result<Vec<Account>> {
    let bytes = read_limited_file(path)?;
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
        .map_err(|_| "账户文本需要使用 UTF-8 编码。")?;
    let mut accounts = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if accounts.len() == MAX_ACCOUNTS {
            return Err(format!("单次最多导入 {MAX_ACCOUNTS} 个账户。"));
        }
        let number = index + 1;
        let account = Account::from_uri(line).map_err(|e| format!("第 {number} 行：{e}"))?;
        // 2FAGuard exports Steam Guard using the same URI scheme as numeric TOTP.
        if account.issuer.eq_ignore_ascii_case("Steam") {
            return Err(format!(
                "第 {number} 行的 Steam Guard 五字符验证码暂不支持。"
            ));
        }
        accounts.push(account);
    }
    if accounts.is_empty() {
        return Err("账户文本为空。请每行填写一条 TOTP 账户链接。".into());
    }
    Ok(accounts)
}

impl Key {
    pub(crate) fn from_header(bytes: &[u8], password: &str) -> Result<Self> {
        if bytes.len() < 52 || !bytes.starts_with(BACKUP_MAGIC) {
            return Err("TwinKey 加密备份格式无效。".into());
        }
        Ok(Self::derive(password, bytes[8..24].try_into().unwrap()))
    }
    pub(crate) fn open(&self, bytes: &mut [u8]) -> Result<Vec<Account>> {
        if bytes.len() < 52 || !bytes.starts_with(BACKUP_MAGIC) || bytes[8..24] != self.salt {
            return Err("备份格式或加密密钥不匹配。".into());
        }
        let nonce = aead::Nonce::assume_unique_for_key(bytes[24..36].try_into().unwrap());
        let plain = self
            .cipher()
            .open_in_place(nonce, aead::Aad::from(BACKUP_MAGIC), &mut bytes[36..])
            .map_err(|_| "密码不正确，或文件已损坏。".to_owned())?;
        decode_accounts(plain)
    }
}

fn decode_accounts(plain: &[u8]) -> Result<Vec<Account>> {
    let accounts: Vec<Account> = serde_json::from_slice(plain).map_err(|_| "账户文件结构无效。")?;
    validate_accounts(&accounts)?;
    Ok(accounts)
}

fn validate_accounts(accounts: &[Account]) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err("账户数量超过上限。".into());
    }
    let mut ids = HashSet::new();
    for a in accounts {
        a.validate()?;
        if !ids.insert(a.id) {
            return Err("账户文件含重复编号。".into());
        }
    }
    Ok(())
}

pub fn write(path: &Path, key: &Key, accounts: &[Account], new_only: bool) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err("单个账户库最多保存 2000 个账户。".into());
    }
    let bytes = key.seal(accounts)?;
    persist(path, &bytes, new_only)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalFile {
    New,
    Hello(Challenge),
    Password([u8; 16]),
}

pub(crate) fn argon2id_key(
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
        .map_err(|_| "无法从密码派生密钥。")?;
    Ok(key)
}

// Every writable format requires a secret in addition to the user's DPAPI credentials.
pub enum LocalKey {
    Hello {
        challenge: Challenge,
        entropy: Zeroizing<[u8; 32]>,
    },
    Password {
        salt: [u8; 16],
        entropy: Zeroizing<[u8; 32]>,
    },
}

impl LocalKey {
    pub fn from_windows(binding: Binding) -> Option<Self> {
        match binding {
            Binding::WindowsUser => None,
            Binding::Hello { challenge, entropy } => Some(Self::Hello { challenge, entropy }),
        }
    }

    pub fn password(password: &str, salt: [u8; 16]) -> Result<Self> {
        // The parameters are part of the TWINKEY3 format.
        let entropy = argon2id_key(password, &salt, 65_536, 4)?;
        Ok(Self::Password { salt, entropy })
    }

    fn entropy(&self) -> &[u8; 32] {
        match self {
            Self::Hello { entropy, .. } | Self::Password { entropy, .. } => entropy,
        }
    }

    fn format(&self) -> LocalFile {
        match self {
            Self::Hello { challenge, .. } => LocalFile::Hello(*challenge),
            Self::Password { salt, .. } => LocalFile::Password(*salt),
        }
    }
}

fn read_header(reader: &mut impl Read) -> Result<LocalFile> {
    let invalid = "本地账户库格式不受支持或文件已损坏。";
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic).map_err(|_| invalid)?;
    if &magic != LOCAL_MAGIC {
        return Err(invalid.into());
    }
    let mut kind = [0];
    reader.read_exact(&mut kind).map_err(|_| invalid)?;
    match kind[0] {
        HELLO_BINDING => {
            let mut challenge = Challenge::default();
            reader.read_exact(&mut challenge).map_err(|_| invalid)?;
            Ok(LocalFile::Hello(challenge))
        }
        PASSWORD_BINDING => {
            let mut salt = [0; 16];
            reader.read_exact(&mut salt).map_err(|_| invalid)?;
            Ok(LocalFile::Password(salt))
        }
        _ => Err(invalid.into()),
    }
}

pub fn inspect(path: &Path) -> Result<LocalFile> {
    match File::open(path) {
        Ok(mut file) => read_header(&mut file),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalFile::New),
        Err(_) => Err("无法读取本地账户库。".into()),
    }
}

#[derive(Serialize, Deserialize)]
struct LocalBackup<A, W> {
    accounts: A,
    webdav: W,
}

pub fn read_local(path: &Path, key: &LocalKey) -> Result<(Vec<Account>, Option<webdav::Backup>)> {
    let mut file = File::open(path).map_err(|_| "无法打开本地账户库。")?;
    let format = read_header(&mut file)?;
    if format != key.format() {
        return Err("账户库与本次解锁凭据不匹配。".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取本地账户库。")?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err("账户库大小无效。".into());
    }
    let plain = system_auth::protect(&bytes, key.entropy(), false).map_err(|e| {
        if matches!(format, LocalFile::Password(_)) {
            "账户库密码不正确，或 Windows 身份与账户库不匹配，或文件已损坏。".to_owned()
        } else {
            e
        }
    })?;
    let data: LocalBackup<Vec<Account>, Option<webdav::Backup>> =
        serde_json::from_slice(&plain).map_err(|_| "账户库内容无效。")?;
    validate_accounts(&data.accounts)?;
    Ok((data.accounts, data.webdav))
}

pub fn write_local(
    path: &Path,
    key: &LocalKey,
    accounts: &[Account],
    webdav: Option<&webdav::Backup>,
    new_only: bool,
) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err("单个账户库最多保存 2000 个账户。".into());
    }
    let plain = Zeroizing::new(
        serde_json::to_vec(&LocalBackup { accounts, webdav }).map_err(|_| "账户编码失败。")?,
    );
    if plain.len() as u64 > LIMIT {
        return Err("账户库超过 8 MiB。".into());
    }
    let sealed = system_auth::protect(&plain, key.entropy(), true)?;
    if sealed.len() as u64 > LIMIT {
        return Err("账户库超过 8 MiB。".into());
    }
    let mut bytes = match key {
        LocalKey::Hello { challenge, .. } => {
            [LOCAL_MAGIC.as_slice(), &[HELLO_BINDING], challenge].concat()
        }
        LocalKey::Password { salt, .. } => {
            [LOCAL_MAGIC.as_slice(), &[PASSWORD_BINDING], salt].concat()
        }
    };
    bytes.extend_from_slice(&sealed);
    persist(path, &bytes, new_only)
}

fn persist(path: &Path, bytes: &[u8], new_only: bool) -> Result<()> {
    let dir = path.parent().ok_or("文件路径无效。")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法写入目录。")?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| "保存失败，请检查磁盘空间。")?;
    if new_only {
        tmp.persist_noclobber(path)
    } else {
        tmp.persist(path)
    }
    .map_err(|_| "保存失败，文件可能已存在、被占用或没有写入权限。")?;
    Ok(())
}

pub struct Location {
    pub file: PathBuf,
    _lock: File,
}
impl Location {
    pub fn open() -> Result<Self> {
        let dir = PathBuf::from(
            std::env::var_os("LOCALAPPDATA").ok_or("无法确定 Windows 本地数据目录。")?,
        )
        .join("TwinKey");
        Self::at(dir)
    }
    pub(crate) fn at(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).map_err(|_| "无法打开本地数据目录。")?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("session.lock"))
            .map_err(|_| "无法打开本地账户库。")?;
        lock.try_lock()
            .map_err(|_| "账户库已被占用。请使用已打开的 TwinKey 窗口。")?;
        Ok(Self {
            file: dir.join("vault-v3.twinkey"),
            _lock: lock,
        })
    }
}
