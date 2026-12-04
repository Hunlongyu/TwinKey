use crate::account::{Account, Result};
#[cfg(windows)]
use crate::system_auth::{self, Challenge};
use crate::webdav;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use twinkey_core::language::text as tr;
pub(crate) use twinkey_core::vault::*;
use zeroize::Zeroizing;

#[cfg(unix)]
const LOCAL_MAGIC: &[u8; 8] = b"TWKUNIX1";
#[cfg(windows)]
const LOCAL_MAGIC: &[u8; 8] = b"TWINKEY3";
#[cfg(windows)]
const HELLO_BINDING: u8 = 1;
const PASSWORD_BINDING: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalFile {
    New,
    #[cfg(windows)]
    Hello(Challenge),
    Password([u8; 16]),
}

// The password format binds the derived key to the current OS credential store.
pub enum LocalKey {
    #[cfg(windows)]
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
    pub fn password(password: &str, salt: [u8; 16], _creating: bool) -> Result<Self> {
        // The parameters are part of the TWINKEY3 format.
        let entropy = argon2id_key(password, &salt, 65_536, 4)?;
        #[cfg(unix)]
        let entropy = crate::unix_vault::bind(&salt, &entropy, _creating)?;
        Ok(Self::Password { salt, entropy })
    }

    fn entropy(&self) -> &[u8; 32] {
        match self {
            #[cfg(windows)]
            Self::Hello { entropy, .. } => entropy,
            Self::Password { entropy, .. } => entropy,
        }
    }

    fn format(&self) -> LocalFile {
        match self {
            #[cfg(windows)]
            Self::Hello { challenge, .. } => LocalFile::Hello(*challenge),
            Self::Password { salt, .. } => LocalFile::Password(*salt),
        }
    }
}

fn read_header(reader: &mut impl Read) -> Result<LocalFile> {
    let invalid = tr(
        "本地账户库格式不受支持或文件已损坏。",
        "Unsupported or damaged local vault.",
    );
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic).map_err(|_| invalid)?;
    if &magic != LOCAL_MAGIC {
        return Err(invalid.into());
    }
    let mut kind = [0];
    reader.read_exact(&mut kind).map_err(|_| invalid)?;
    match kind[0] {
        #[cfg(windows)]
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
        Err(_) => Err(tr("无法读取本地账户库。", "Could not read local vault.").into()),
    }
}

#[derive(Serialize, Deserialize)]
struct LocalBackup<A, W> {
    accounts: A,
    webdav: W,
}

pub fn read_local(path: &Path, key: &LocalKey) -> Result<(Vec<Account>, Option<webdav::Backup>)> {
    let mut file =
        File::open(path).map_err(|_| tr("无法打开本地账户库。", "Could not open local vault."))?;
    let format = read_header(&mut file)?;
    if format != key.format() {
        return Err(tr(
            "账户库与本次解锁凭据不匹配。",
            "Unlock credentials do not match this vault.",
        )
        .into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| tr("无法读取本地账户库。", "Could not read local vault."))?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(tr("账户库大小无效。", "Invalid vault size.").into());
    }
    #[cfg(windows)]
    let plain = system_auth::protect(&bytes, key.entropy(), false).map_err(|e| {
        if matches!(format, LocalFile::Password(_)) {
            tr(
                "账户库密码不正确，或 Windows 身份与账户库不匹配，或文件已损坏。",
                "Incorrect vault password, Windows identity mismatch or damaged file.",
            )
            .to_owned()
        } else {
            e
        }
    })?;
    #[cfg(unix)]
    let plain = crate::unix_vault::open(bytes, key.entropy())?;
    let data: LocalBackup<Vec<Account>, Option<webdav::Backup>> = serde_json::from_slice(&plain)
        .map_err(|_| tr("账户库内容无效。", "Invalid vault contents."))?;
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
        return Err(tr(
            "单个账户库最多保存 2000 个账户。",
            "A vault can hold up to 2,000 accounts.",
        )
        .into());
    }
    let plain = Zeroizing::new(
        serde_json::to_vec(&LocalBackup { accounts, webdav })
            .map_err(|_| tr("账户编码失败。", "Could not encode account."))?,
    );
    if plain.len() as u64 > LIMIT {
        return Err(tr("账户库超过 8 MiB。", "Vault exceeds 8 MiB.").into());
    }
    #[cfg(unix)]
    let sealed = crate::unix_vault::seal(plain, key.entropy())?;
    #[cfg(windows)]
    let sealed = system_auth::protect(&plain, key.entropy(), true)?;
    if sealed.len() as u64 > LIMIT {
        return Err(tr("账户库超过 8 MiB。", "Vault exceeds 8 MiB.").into());
    }
    let mut bytes = match key {
        #[cfg(windows)]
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
        #[cfg(unix)]
        let dir = dirs::data_local_dir()
            .filter(|p| p.is_absolute())
            .ok_or(tr(
                "无法确定用户数据目录。",
                "Could not locate user data directory.",
            ))?
            .join("TwinKey");
        #[cfg(windows)]
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(tr(
            "无法确定 Windows 本地数据目录。",
            "Could not locate Windows local data directory.",
        ))?)
        .join("TwinKey");
        Self::at(dir)
    }
    pub(crate) fn at(dir: PathBuf) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|_| {
                    tr(
                        "无法创建私有数据目录。",
                        "Could not create private data directory.",
                    )
                })?;
        }
        #[cfg(windows)]
        fs::create_dir_all(&dir).map_err(|_| {
            tr(
                "无法打开本地数据目录。",
                "Could not open local data directory.",
            )
        })?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("session.lock"))
            .map_err(|_| tr("无法打开本地账户库。", "Could not open local vault."))?;
        lock.try_lock().map_err(|_| {
            tr(
                "账户库已被占用。请使用已打开的 TwinKey 窗口。",
                "Vault in use. Switch to the open TwinKey window.",
            )
        })?;
        Ok(Self {
            file: dir.join("vault-v3.twinkey"),
            _lock: lock,
        })
    }
}
