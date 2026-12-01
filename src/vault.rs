use crate::account::{Account, Result};
use crate::external_backup;
use crate::system_auth::{Binding, Challenge};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"TWINKEY1";
const WINDOWS_MAGIC: &[u8; 8] = b"TWINKEY2";
const LIMIT: u64 = 8 * 1024 * 1024;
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
    fn seal(&self, accounts: &[Account]) -> Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let mut data = Zeroizing::new(serde_json::to_vec(accounts).map_err(|_| "账户编码失败。")?);
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(MAGIC),
                &mut *data,
            )
            .map_err(|_| "加密失败。")?;
        let mut out = Vec::new();
        out.extend(MAGIC);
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

pub fn read_legacy(path: &Path, password: &str) -> Result<Vec<Account>> {
    open_v1(&mut read_limited_file(path)?, password)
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
    } else if bytes.starts_with(MAGIC) {
        open_v1(&mut bytes, password)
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

fn open_v1(bytes: &mut [u8], password: &str) -> Result<Vec<Account>> {
    if bytes.len() < 52 || !bytes.starts_with(MAGIC) {
        return Err("不是有效的 TwinKey v1 加密文件。".into());
    }
    let key = Key::derive(password, bytes[8..24].try_into().unwrap());
    let nonce = aead::Nonce::assume_unique_for_key(bytes[24..36].try_into().unwrap());
    let plain = key
        .cipher()
        .open_in_place(nonce, aead::Aad::from(MAGIC), &mut bytes[36..])
        .map_err(|_| "密码不正确，或文件已损坏。".to_owned())?;
    decode_accounts(plain)
}

fn decode_accounts(plain: &[u8]) -> Result<Vec<Account>> {
    let accounts: Vec<Account> = serde_json::from_slice(plain).map_err(|_| "账户文件结构无效。")?;
    if accounts.len() > MAX_ACCOUNTS {
        return Err("账户数量超过上限。".into());
    }
    let mut ids = HashSet::new();
    for a in &accounts {
        a.validate()?;
        if !ids.insert(a.id) {
            return Err("账户文件含重复编号。".into());
        }
    }
    Ok(accounts)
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
    Legacy,
    Windows(Option<Challenge>),
}

fn read_header(reader: &mut impl Read) -> Result<LocalFile> {
    let invalid = "本地账户库格式无效或已损坏。";
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic).map_err(|_| invalid)?;
    if &magic == MAGIC {
        return Ok(LocalFile::Legacy);
    }
    if &magic != WINDOWS_MAGIC {
        return Err(invalid.into());
    }
    let mut kind = [0];
    reader.read_exact(&mut kind).map_err(|_| invalid)?;
    match kind[0] {
        0 => Ok(LocalFile::Windows(None)),
        1 => {
            let mut challenge = Challenge::default();
            reader.read_exact(&mut challenge).map_err(|_| invalid)?;
            Ok(LocalFile::Windows(Some(challenge)))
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

pub fn read_local(path: &Path, binding: &Binding) -> Result<Vec<Account>> {
    let mut file = File::open(path).map_err(|_| "无法打开本地账户库。")?;
    let protector = match read_header(&mut file)? {
        LocalFile::Windows(None) => &Binding::WindowsUser,
        LocalFile::Windows(Some(c)) if binding.challenge() == Some(c) => binding,
        _ => return Err("账户库与本次 Windows 验证不匹配。".into()),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取本地账户库。")?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err("账户库大小无效。".into());
    }
    decode_accounts(&protector.protect(&bytes, false)?)
}

pub fn write_local(
    path: &Path,
    binding: &Binding,
    accounts: &[Account],
    new_only: bool,
) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err("单个账户库最多保存 2000 个账户。".into());
    }
    let plain = Zeroizing::new(serde_json::to_vec(accounts).map_err(|_| "账户编码失败。")?);
    if plain.len() as u64 > LIMIT {
        return Err("账户库超过 8 MiB。".into());
    }
    let sealed = binding.protect(&plain, true)?;
    if sealed.len() as u64 > LIMIT {
        return Err("账户库超过 8 MiB。".into());
    }
    let mut bytes = WINDOWS_MAGIC.to_vec();
    bytes.push(u8::from(binding.challenge().is_some()));
    if let Some(challenge) = binding.challenge() {
        bytes.extend(challenge);
    }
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
            file: dir.join("vault.twinkey"),
            _lock: lock,
        })
    }
}
