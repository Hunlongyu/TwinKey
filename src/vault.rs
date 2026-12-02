use crate::account::{Account, Result};
use crate::system_auth::{self, Binding, Challenge};
use crate::webdav;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
pub(crate) use twinkey_core::vault::*;
use zeroize::Zeroizing;

const LOCAL_MAGIC: &[u8; 8] = b"TWINKEY3";
const HELLO_BINDING: u8 = 1;
const PASSWORD_BINDING: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalFile {
    New,
    Hello(Challenge),
    Password([u8; 16]),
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
