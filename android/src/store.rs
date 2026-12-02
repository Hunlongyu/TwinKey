use crate::platform;
use ring::{aead, hmac};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use twinkey_core::{
    account::{self, Account, Result},
    vault::{self, LIMIT, MAX_ACCOUNTS},
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"TKANDR01";
const HEADER: usize = 8 + 16 + 60;
const NONCE: usize = 12;

pub struct Vault {
    pub accounts: Vec<Account>,
    path: PathBuf,
    header: [u8; HEADER],
    key: Zeroizing<[u8; 32]>,
    _lock: File,
}

impl Vault {
    pub fn open(path: &Path, password: &str, create: bool) -> Result<Self> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(|_| "无法打开本地目录。")?;
        lock.try_lock().map_err(|_| "账户库正被另一个窗口使用。")?;
        let mut header = [0; HEADER];
        let mut body = Zeroizing::new(Vec::new());
        let device = if create {
            if password.trim().chars().count() < 15 {
                return Err("账户库密码至少需要 15 个字符。".into());
            }
            if path.try_exists().map_err(|_| "无法检查账户库。")? {
                return Err("账户库已存在，请重新解锁。".into());
            }
            header[..8].copy_from_slice(MAGIC);
            header[8..24].copy_from_slice(&vault::random::<16>()?);
            let secret = Zeroizing::new(vault::random::<32>()?.to_vec());
            let wrapped = platform::device_key(&secret, true)?;
            if wrapped.len() != 60 {
                return Err("设备密钥格式无效。".into());
            }
            header[24..].copy_from_slice(&wrapped);
            secret
        } else {
            let mut file = File::open(path).map_err(|_| "无法打开账户库。")?;
            file.read_exact(&mut header).map_err(|_| "账户库不完整。")?;
            if &header[..8] != MAGIC {
                return Err("账户库格式无效。".into());
            }
            file.take(LIMIT + 1)
                .read_to_end(&mut body)
                .map_err(|_| "无法读取账户库。")?;
            if body.len() < NONCE + 16 || body.len() as u64 > LIMIT {
                return Err("账户库大小无效。".into());
            }
            platform::device_key(&header[24..], false)?
        };
        if device.len() != 32 {
            return Err("设备密钥无效。".into());
        }
        let password_key =
            vault::argon2id_key(password, header[8..24].try_into().unwrap(), 65_536, 4)?;
        let mac = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, password_key.as_ref()),
            &device,
        );
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(mac.as_ref());
        let mut store = Self {
            accounts: Vec::new(),
            path: path.into(),
            header,
            key,
            _lock: lock,
        };
        if create {
            store.save(&[], true)?;
        } else {
            let (nonce, ciphertext) = body.split_at_mut(NONCE);
            let plain = store
                .cipher()
                .open_in_place(
                    aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
                    aead::Aad::from(&store.header),
                    ciphertext,
                )
                .map_err(|_| "密码不正确，或账户库已损坏。")?;
            store.accounts = serde_json::from_slice(plain).map_err(|_| "账户库内容无效。")?;
            vault::validate_accounts(&store.accounts)?;
            account::sort_accounts(&mut store.accounts);
        }
        Ok(store)
    }

    fn cipher(&self) -> aead::LessSafeKey {
        aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, self.key.as_ref()).unwrap(),
        )
    }

    fn save(&self, accounts: &[Account], create: bool) -> Result<()> {
        let nonce = vault::random::<NONCE>()?;
        let mut data = Zeroizing::new(serde_json::to_vec(accounts).map_err(|_| "账户编码失败。")?);
        if data.len() as u64 + (NONCE + 16) as u64 > LIMIT {
            return Err("账户库超过 8 MiB。".into());
        }
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(&self.header),
                &mut *data,
            )
            .map_err(|_| "加密失败。")?;
        vault::persist(
            &self.path,
            &[self.header.as_slice(), &nonce, &data].concat(),
            create,
        )
    }

    pub fn update<T>(&mut self, f: impl FnOnce(&mut Vec<Account>) -> Result<T>) -> Result<T> {
        let mut next = self.accounts.clone();
        let result = f(&mut next)?;
        vault::validate_accounts(&next)?;
        account::sort_accounts(&mut next);
        self.save(&next, false)?;
        self.accounts = next;
        Ok(result)
    }

    pub fn merge(&mut self, accounts: Vec<Account>) -> Result<usize> {
        self.update(|existing| {
            let before = existing.len();
            for mut entry in accounts {
                if existing.iter().any(|old| old.same_token(&entry)) {
                    continue;
                }
                if existing.len() == MAX_ACCOUNTS {
                    return Err("账户数量超过上限。".into());
                }
                while existing.iter().any(|old| old.id == entry.id) {
                    entry.id = account::fresh_id()?;
                }
                existing.push(entry);
            }
            Ok(existing.len() - before)
        })
    }
}
