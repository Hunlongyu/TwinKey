use crate::{
    account::{self, Account, Result},
    system_auth::Binding,
    vault::{self, Key, LocalFile, LocalKey, Location},
    webdav::{Backup, Batch, Config},
};
use std::{
    collections::HashSet,
    num::NonZeroU32,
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
    clipboard: Option<(NonZeroU32, Instant)>,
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
    pub fn finish_unlock(&mut self, source: LocalFile, binding: Binding) -> Result<()> {
        if !matches!(self.mode, Mode::Locked) || vault::inspect(&self.location.file)? != source {
            return Err("账户库已更改，请重新验证。".into());
        }
        let key = LocalKey::from_windows(binding);
        self.active = Instant::now();
        match (source, key) {
            (LocalFile::Password(salt), _) => self.mode = Mode::Password(Some(salt)),
            (LocalFile::New, None) => self.mode = Mode::Password(None),
            (LocalFile::Hello(_), None) => {
                return Err("此账户库需要原 Windows Hello 凭据。".into());
            }
            (_, Some(key)) => return self.open_local(source, key),
        }
        Ok(())
    }

    pub fn unlock_password(&mut self, password: &str, confirmation: Option<&str>) -> Result<()> {
        if self.idle() {
            self.lock();
        }
        let Mode::Password(saved_salt) = self.mode else {
            return Err("请先验证 Windows 身份。".into());
        };
        let source = saved_salt.map_or(LocalFile::New, LocalFile::Password);
        if vault::inspect(&self.location.file)? != source {
            return Err("账户库已更改，请重新验证。".into());
        }
        let salt = match saved_salt {
            Some(salt) => salt,
            None => {
                if password.trim().chars().count() < 15 {
                    return Err("账户库密码至少需要 15 个字符。".into());
                }
                if Some(password) != confirmation {
                    return Err("两次输入的账户库密码不一致。".into());
                }
                vault::random()?
            }
        };
        self.open_local(source, LocalKey::password(password, salt)?)
    }

    fn open_local(&mut self, source: LocalFile, key: LocalKey) -> Result<()> {
        let (mut accounts, webdav) = match source {
            LocalFile::New => {
                vault::write_local(&self.location.file, &key, &[], None, true)?;
                (Vec::new(), None)
            }
            LocalFile::Password(_) | LocalFile::Hello(_) => {
                vault::read_local(&self.location.file, &key)?
            }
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
            if enqueue && next.len() > self.accounts.len() {
                let existing: HashSet<_> = self.accounts.iter().map(|a| a.id).collect();
                let added = next
                    .iter()
                    .map(|a| a.id)
                    .filter(|id| !existing.contains(id))
                    .collect();
                backup.pending.push(Batch::new(added)?);
            } else if next.len() < self.accounts.len() {
                let live: HashSet<_> = next.iter().map(|a| a.id).collect();
                for batch in &mut backup.pending {
                    batch.accounts.retain(|id| live.contains(id));
                }
                backup.pending.retain(|b| !b.accounts.is_empty());
            }
        }
        vault::write_local(&self.location.file, key, &next, webdav.as_ref(), false)?;
        self.accounts = next;
        self.webdav = webdav;
        Ok(())
    }
    pub fn configure_webdav(&mut self, config: Option<Config>) -> Result<()> {
        let backup = match config {
            Some(config) => Some(Backup {
                config,
                pending: vec![Batch::new(self.accounts.iter().map(|a| a.id).collect())?],
            }),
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
        let backup = self.webdav.as_ref()?;
        let batch = backup.pending.first()?;
        let ids: HashSet<_> = batch.accounts.iter().copied().collect();
        let accounts = self
            .accounts
            .iter()
            .filter(|a| ids.contains(&a.id))
            .cloned()
            .collect();
        Some((backup.config.clone(), batch.id, accounts))
    }
    pub fn uploaded(&mut self, id: [u8; 16]) -> Result<()> {
        if let Some(mut backup) = self.webdav.clone()
            && backup.pending.first().is_some_and(|b| b.id == id)
        {
            backup.pending.remove(0);
            self.save_webdav(Some(backup))?;
        }
        Ok(())
    }
    pub fn copy(&mut self, id: u64) -> Result<()> {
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
        write: impl FnOnce(&str) -> Result<Option<NonZeroU32>>,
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
                if accounts.iter().any(|b| b.same_token(&a)) {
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
