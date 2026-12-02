#[cfg(windows)]
use crate::system_auth::{Challenge, HelloProof};
#[cfg(target_os = "macos")]
use arboard::SetExtApple;
#[cfg(target_os = "linux")]
use arboard::SetExtLinux;
#[cfg(windows)]
type ClipboardReceipt = std::num::NonZeroU32;
#[cfg(unix)]
struct ClipboardReceipt {
    owner: arboard::Clipboard,
    code: zeroize::Zeroizing<String>,
}
use crate::{
    account::{self, Account, Result},
    vault::{self, Key, LocalFile, LocalKey, Location},
    webdav::{Backup, Config},
};
use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub enum Mode {
    Locked,
    Password(Option<[u8; 16]>),
    Open(LocalKey),
}
pub struct Session {
    pub accounts: Vec<Account>,
    pub webdav: Option<Backup>,
    pub mode: Mode,
    pub location: Location,
    pub active: Instant,
    clipboard: Option<(ClipboardReceipt, Instant)>,
}

impl Session {
    pub fn start() -> Result<Self> {
        Self::at(Location::open()?)
    }
    pub(crate) fn at(location: Location) -> Result<Self> {
        Ok(Self {
            accounts: Vec::new(),
            webdav: None,
            mode: Mode::Locked,
            location,
            active: Instant::now(),
            clipboard: None,
        })
    }
    pub fn idle(&self) -> bool {
        !matches!(self.mode, Mode::Locked) && self.active.elapsed() >= Duration::from_secs(300)
    }
    pub fn begin_unlock(&mut self) -> Result<LocalFile> {
        let source = self.locked_source()?;
        if let LocalFile::Password(salt) = source {
            self.mode = Mode::Password(Some(salt));
            self.active = Instant::now();
        }
        Ok(source)
    }

    pub fn setup_password(&mut self) -> Result<()> {
        if self.locked_source()? != LocalFile::New {
            return Err("账户库已存在，请重新解锁。".into());
        }
        self.mode = Mode::Password(None);
        self.active = Instant::now();
        Ok(())
    }

    fn locked_source(&self) -> Result<LocalFile> {
        if !matches!(self.mode, Mode::Locked) {
            return Err("账户库状态已更改，请重新解锁。".into());
        }
        vault::inspect(&self.location.file)
    }

    #[cfg(windows)]
    pub fn finish_hello(&mut self, saved: Option<Challenge>, proof: HelloProof) -> Result<()> {
        let source = saved.map_or(LocalFile::New, LocalFile::Hello);
        if self.locked_source()? != source || saved.is_some_and(|c| c != proof.challenge) {
            return Err("账户库与本次 Windows Hello 凭据不匹配。".into());
        }
        self.open_local(
            source,
            LocalKey::Hello {
                challenge: proof.challenge,
                entropy: proof.entropy,
            },
        )
    }

    pub fn unlock_password(&mut self, password: &str, confirmation: Option<&str>) -> Result<()> {
        if self.idle() {
            self.lock();
        }
        let Mode::Password(saved_salt) = self.mode else {
            return Err("请重新打开账户库解锁页。".into());
        };
        let source = saved_salt.map_or(LocalFile::New, LocalFile::Password);
        if vault::inspect(&self.location.file)? != source {
            return Err("账户库已更改，请重新验证。".into());
        }
        let salt = match saved_salt {
            Some(salt) => salt,
            None => {
                vault::validate_local_password(password)?;
                if Some(password) != confirmation {
                    return Err("两次输入的账户库密码不一致。".into());
                }
                vault::random()?
            }
        };
        self.open_local(
            source,
            LocalKey::password(password, salt, saved_salt.is_none())?,
        )
    }

    fn open_local(&mut self, source: LocalFile, key: LocalKey) -> Result<()> {
        let (mut accounts, webdav) = match source {
            #[cfg(windows)]
            LocalFile::Hello(_) => vault::read_local(&self.location.file, &key)?,
            LocalFile::New => {
                vault::write_local(&self.location.file, &key, &[], None, true)?;
                (Vec::new(), None)
            }
            LocalFile::Password(_) => vault::read_local(&self.location.file, &key)?,
        };
        account::sort_accounts(&mut accounts);
        self.accounts = accounts;
        self.webdav = webdav;
        self.mode = Mode::Open(key);
        self.active = Instant::now();
        Ok(())
    }
    pub fn lock(&mut self) {
        self.clear_clipboard(true);
        self.accounts.clear();
        self.webdav = None;
        self.mode = Mode::Locked;
    }
    pub fn mutate(&mut self, update: impl FnOnce(&mut Vec<Account>) -> Result<()>) -> Result<()> {
        self.mutate_accounts(true, update)
    }
    fn binding(&self) -> Result<&LocalKey> {
        let Mode::Open(key) = &self.mode else {
            return Err("请先创建或解锁账户库。".into());
        };
        if self.idle() {
            return Err("账户库已锁定，请重新解锁。".into());
        }
        Ok(key)
    }
    fn mutate_accounts(
        &mut self,
        enqueue: bool,
        update: impl FnOnce(&mut Vec<Account>) -> Result<()>,
    ) -> Result<()> {
        let key = self.binding()?;
        let mut next = self.accounts.clone();
        update(&mut next)?;
        account::sort_accounts(&mut next);
        let mut webdav = self.webdav.clone();
        if let Some(backup) = &mut webdav {
            backup.track(&self.accounts, &next, enqueue)?;
        }
        vault::write_local(&self.location.file, key, &next, webdav.as_ref(), false)?;
        self.accounts = next;
        self.webdav = webdav;
        Ok(())
    }
    pub fn configure_webdav(&mut self, config: Option<Config>) -> Result<()> {
        let backup = match config {
            Some(config) => Some(Backup::start(config, &self.accounts)?),
            None => None,
        };
        self.save_webdav(backup)
    }
    fn save_webdav(&mut self, backup: Option<Backup>) -> Result<()> {
        vault::write_local(
            &self.location.file,
            self.binding()?,
            &self.accounts,
            backup.as_ref(),
            false,
        )?;
        self.webdav = backup;
        Ok(())
    }
    pub fn next_upload(&self) -> Option<(Config, [u8; 16], Vec<Account>)> {
        self.binding().ok()?;
        self.webdav.as_ref()?.next(&self.accounts)
    }
    pub fn uploaded(&mut self, id: [u8; 16]) -> Result<()> {
        if let Some(mut backup) = self.webdav.clone()
            && backup.acknowledge(id)
        {
            self.save_webdav(Some(backup))?;
        }
        Ok(())
    }
    pub fn copy(&mut self, id: u64) -> Result<()> {
        #[cfg(unix)]
        return self.copy_with(id, |code| {
            let mut owner = arboard::Clipboard::new().map_err(|_| "无法打开系统剪贴板。")?;
            owner
                .set()
                .exclude_from_history()
                .text(code)
                .map_err(|_| "复制失败，请重试。")?;
            Ok(Some(ClipboardReceipt {
                owner,
                code: zeroize::Zeroizing::new(code.to_owned()),
            }))
        });
        #[cfg(windows)]
        self.copy_with(id, |code| {
            let _guard = clipboard_win::Clipboard::new_attempts(12)
                .map_err(|_| "剪贴板正被占用，请重试。")?;
            clipboard_win::raw::set_string(code).map_err(|_| "复制失败，请重试。")?;
            Ok(clipboard_win::seq_num())
        })
    }
    pub(crate) fn copy_with(
        &mut self,
        id: u64,
        write: impl FnOnce(&str) -> Result<Option<ClipboardReceipt>>,
    ) -> Result<()> {
        if self.idle() {
            return Err("账户库已锁定，请重新解锁。".into());
        }
        let a = self
            .accounts
            .iter()
            .find(|a| a.id == id)
            .ok_or("找不到账户。")?;
        let time = now();
        self.clipboard = write(&a.code(time))?.map(|seq| {
            (
                seq,
                Instant::now()
                    + Duration::from_secs(u64::from(a.period) - time % u64::from(a.period)),
            )
        });
        self.mutate(|list| {
            if let Some(a) = list.iter_mut().find(|a| a.id == id) {
                a.copies = a.copies.saturating_add(1);
            }
            Ok(())
        })
        .map_err(|e| format!("验证码已复制，次数未保存。{e}"))
    }
    pub fn clear_clipboard(&mut self, force: bool) {
        #[cfg(unix)]
        if let Some((receipt, deadline)) = self.clipboard.as_mut()
            && (force || Instant::now() >= *deadline)
        {
            if receipt.owner.get_text().ok().as_deref() == Some(receipt.code.as_str()) {
                let _ = receipt.owner.clear();
            }
            self.clipboard = None;
        }
        #[cfg(windows)]
        if let Some((seq, deadline)) = self.clipboard
            && (force || Instant::now() >= deadline)
            && let Ok(_guard) = clipboard_win::Clipboard::new_attempts(2)
            && (clipboard_win::seq_num() != Some(seq) || clipboard_win::empty().is_ok())
        {
            self.clipboard = None;
        }
    }
    pub fn export(&self, path: &Path, password: &str) -> Result<()> {
        if !matches!(self.mode, Mode::Open(_)) {
            return Err("请先解锁个人账户库。".into());
        }
        if self.idle() {
            return Err("请重新解锁账户库。".into());
        }
        if path
            .canonicalize()
            .ok()
            .is_some_and(|p| self.location.file.canonicalize().ok().as_ref() == Some(&p))
        {
            return Err("请选择账户库以外的备份位置。".into());
        }
        vault::write(path, &Key::create(password)?, &self.accounts, false)
    }
    pub fn restore(&mut self, path: &Path, password: &str) -> Result<usize> {
        self.merge_from(true, || vault::read_backup(path, password))
    }
    pub fn import_uri_list(&mut self, path: &Path) -> Result<usize> {
        self.merge_from(true, || vault::read_uri_list(path))
    }
    pub fn restore_webdav(&mut self, accounts: Vec<Account>) -> Result<usize> {
        self.merge_from(false, || Ok(accounts))
    }
    fn merge_from(
        &mut self,
        enqueue: bool,
        load: impl FnOnce() -> Result<Vec<Account>>,
    ) -> Result<usize> {
        if !matches!(self.mode, Mode::Open(_)) || self.idle() {
            return Err("请先解锁账户库。".into());
        }
        let incoming = load()?;
        let mut added = 0;
        self.mutate_accounts(enqueue, |accounts| {
            for mut a in incoming {
                if let Some(local) = accounts.iter_mut().find(|b| b.same_token(&a)) {
                    local.icon.merge(&a.icon);
                    continue;
                }
                while accounts.iter().any(|b| b.id == a.id) {
                    a.id = account::fresh_id()?;
                }
                accounts.push(a);
                added += 1;
            }
            Ok(())
        })?;
        Ok(added)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.clear_clipboard(true);
    }
}
