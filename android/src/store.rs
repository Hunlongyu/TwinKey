use crate::platform;
use ring::{aead, hmac};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use twinkey_core::language::text as tr;
use twinkey_core::{
    account::{self, Account, Result},
    vault::{self, LIMIT, MAX_ACCOUNTS},
    webdav::{Backup, Config},
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"TKANDR01";
const HEADER: usize = 8 + 16 + 60;
const NONCE: usize = 12;

#[derive(Serialize, Deserialize)]
struct Contents<A, B> {
    accounts: A,
    webdav: B,
}

pub struct Vault {
    pub webdav: Option<Backup>,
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
            .map_err(|_| tr("无法打开本地目录。", "Could not open local directory."))?;
        lock.try_lock().map_err(|_| {
            tr(
                "账户库正被另一个窗口使用。",
                "Another window is using this vault.",
            )
        })?;
        let mut header = [0; HEADER];
        let mut body = Zeroizing::new(Vec::new());
        let device = if create {
            vault::validate_local_password(password)?;
            if path
                .try_exists()
                .map_err(|_| tr("无法检查账户库。", "Could not inspect vault."))?
            {
                return Err(tr(
                    "账户库已存在，请重新解锁。",
                    "Vault already exists. Unlock it again.",
                )
                .into());
            }
            header[..8].copy_from_slice(MAGIC);
            header[8..24].copy_from_slice(&vault::random::<16>()?);
            let secret = Zeroizing::new(vault::random::<32>()?.to_vec());
            let wrapped = platform::device_key(&secret, true)?;
            if wrapped.len() != 60 {
                return Err(tr("设备密钥格式无效。", "Invalid device key format.").into());
            }
            header[24..].copy_from_slice(&wrapped);
            secret
        } else {
            let mut file =
                File::open(path).map_err(|_| tr("无法打开账户库。", "Could not open vault."))?;
            file.read_exact(&mut header)
                .map_err(|_| tr("账户库不完整。", "Incomplete vault."))?;
            if &header[..8] != MAGIC {
                return Err(tr("账户库格式无效。", "Invalid vault format.").into());
            }
            file.take(LIMIT + 1)
                .read_to_end(&mut body)
                .map_err(|_| tr("无法读取账户库。", "Could not read vault."))?;
            if body.len() < NONCE + 16 || body.len() as u64 > LIMIT {
                return Err(tr("账户库大小无效。", "Invalid vault size.").into());
            }
            platform::device_key(&header[24..], false)?
        };
        if device.len() != 32 {
            return Err(tr("设备密钥无效。", "Invalid device key.").into());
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
            webdav: None,
            path: path.into(),
            header,
            key,
            _lock: lock,
        };
        if create {
            store.save(&[], None, true)?;
        } else {
            let (nonce, ciphertext) = body.split_at_mut(NONCE);
            let plain = store
                .cipher()
                .open_in_place(
                    aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
                    aead::Aad::from(&store.header),
                    ciphertext,
                )
                .map_err(|_| {
                    tr(
                        "密码不正确，或账户库已损坏。",
                        "Incorrect password or damaged vault.",
                    )
                })?;
            // Android 0.2.1 wrote the account array directly into the same encrypted envelope.
            if plain.starts_with(b"[") {
                store.accounts = serde_json::from_slice(plain)
                    .map_err(|_| tr("账户库内容无效。", "Invalid vault contents."))?;
            } else {
                let contents: Contents<Vec<Account>, Option<Backup>> =
                    serde_json::from_slice(plain)
                        .map_err(|_| tr("账户库内容无效。", "Invalid vault contents."))?;
                store.accounts = contents.accounts;
                store.webdav = contents.webdav;
            }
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

    // The Android picker can background and lock the vault. Keep the unsaved form
    // encrypted in memory until the same vault is unlocked again.
    pub fn seal_edit(&self, draft: &impl Serialize) -> Result<Zeroizing<Vec<u8>>> {
        let nonce = vault::random::<NONCE>()?;
        let mut bytes = Zeroizing::new(
            serde_json::to_vec(draft)
                .map_err(|_| tr("无法保留编辑内容。", "Could not preserve edits."))?,
        );
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(b"TwinKey-account-edit"),
                &mut *bytes,
            )
            .map_err(|_| tr("无法保留编辑内容。", "Could not preserve edits."))?;
        bytes.extend_from_slice(&nonce);
        Ok(bytes)
    }
    pub fn open_edit<T: serde::de::DeserializeOwned>(&self, bytes: &mut [u8]) -> Result<T> {
        let end = bytes
            .len()
            .checked_sub(NONCE)
            .ok_or(tr("无效的编辑内容。", "Invalid edits."))?;
        let (data, nonce) = bytes.split_at_mut(end);
        let plain = self
            .cipher()
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
                aead::Aad::from(b"TwinKey-account-edit"),
                data,
            )
            .map_err(|_| tr("无法恢复编辑内容。", "Could not restore edits."))?;
        serde_json::from_slice(plain)
            .map_err(|_| tr("无法恢复编辑内容。", "Could not restore edits.").into())
    }

    fn save(&self, accounts: &[Account], webdav: Option<&Backup>, create: bool) -> Result<()> {
        let nonce = vault::random::<NONCE>()?;
        let mut data = Zeroizing::new(
            serde_json::to_vec(&Contents { accounts, webdav })
                .map_err(|_| tr("账户编码失败。", "Could not encode account."))?,
        );
        if data.len() as u64 + (NONCE + 16) as u64 > LIMIT {
            return Err(tr("账户库超过 8 MiB。", "Vault exceeds 8 MiB.").into());
        }
        self.cipher()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(&self.header),
                &mut *data,
            )
            .map_err(|_| tr("加密失败。", "Encryption failed."))?;
        vault::persist(
            &self.path,
            &[self.header.as_slice(), &nonce, &data].concat(),
            create,
        )
    }

    pub fn update<T>(&mut self, f: impl FnOnce(&mut Vec<Account>) -> Result<T>) -> Result<T> {
        self.change(true, f)
    }

    fn change<T>(
        &mut self,
        enqueue: bool,
        f: impl FnOnce(&mut Vec<Account>) -> Result<T>,
    ) -> Result<T> {
        let mut next = self.accounts.clone();
        let result = f(&mut next)?;
        vault::validate_accounts(&next)?;
        account::sort_accounts(&mut next);
        let mut backup = self.webdav.clone();
        if let Some(b) = &mut backup {
            b.track(&self.accounts, &next, enqueue)?;
        }
        self.save(&next, backup.as_ref(), false)?;
        self.webdav = backup;
        self.accounts = next;
        Ok(result)
    }

    pub fn configure_webdav(&mut self, config: Option<Config>) -> Result<()> {
        let backup = config
            .map(|c| Backup::start(c, &self.accounts))
            .transpose()?;
        self.save(&self.accounts, backup.as_ref(), false)?;
        self.webdav = backup;
        Ok(())
    }

    pub fn uploaded(&mut self, id: [u8; 16]) -> Result<()> {
        if let Some(mut backup) = self.webdav.clone()
            && backup.acknowledge(id)
        {
            self.save(&self.accounts, Some(&backup), false)?;
            self.webdav = Some(backup);
        }
        Ok(())
    }

    pub fn merge(&mut self, accounts: Vec<Account>, enqueue: bool) -> Result<usize> {
        self.change(enqueue, |existing| {
            let before = existing.len();
            for mut entry in accounts {
                if let Some(local) = existing.iter_mut().find(|old| old.same_token(&entry)) {
                    local.icon.merge(&entry.icon);
                    continue;
                }
                if existing.len() == MAX_ACCOUNTS {
                    return Err(tr("账户数量超过上限。", "Account limit exceeded.").into());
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
