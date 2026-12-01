use crate::{
    account::{self, Account, Result},
    system_auth::Binding,
    vault::{self, Key, LocalFile, Location},
};
use std::{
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
    Migrate(Binding),
    Open(Binding),
}
pub struct Session {
    pub accounts: Vec<Account>,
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
        let mut accounts = match source {
            LocalFile::New => {
                vault::write_local(&self.location.file, &binding, &[], true)?;
                Vec::new()
            }
            LocalFile::Legacy => {
                self.mode = Mode::Migrate(binding);
                self.active = Instant::now();
                return Ok(());
            }
            LocalFile::Windows(challenge) => {
                let accounts = vault::read_local(&self.location.file, &binding)?;
                if challenge.is_none() && binding.challenge().is_some() {
                    vault::write_local(&self.location.file, &binding, &accounts, false)?;
                }
                accounts
            }
        };
        account::sort_accounts(&mut accounts);
        self.accounts = accounts;
        self.mode = Mode::Open(binding);
        self.active = Instant::now();
        Ok(())
    }
    pub fn migrate(&mut self, password: &str) -> Result<()> {
        if self.idle() {
            self.lock();
        }
        let Mode::Migrate(binding) = &self.mode else {
            return Err("请重新验证 Windows 身份。".into());
        };
        let mut accounts = vault::read_legacy(&self.location.file, password)?;
        account::sort_accounts(&mut accounts);
        vault::write_local(&self.location.file, binding, &accounts, false)?;
        let Mode::Migrate(binding) = std::mem::replace(&mut self.mode, Mode::Locked) else {
            unreachable!()
        };
        self.accounts = accounts;
        self.mode = Mode::Open(binding);
        self.active = Instant::now();
        Ok(())
    }
    pub fn lock(&mut self) {
        self.clear_clipboard(true);
        self.accounts.clear();
        self.mode = Mode::Locked;
    }
    pub fn mutate(&mut self, update: impl FnOnce(&mut Vec<Account>) -> Result<()>) -> Result<()> {
        let Mode::Open(key) = &self.mode else {
            return Err("请先创建或解锁账户库。".into());
        };
        if self.idle() {
            return Err("账户库已锁定，请重新解锁。".into());
        }
        let mut next = self.accounts.clone();
        update(&mut next)?;
        account::sort_accounts(&mut next);
        vault::write_local(&self.location.file, key, &next, false)?;
        self.accounts = next;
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
        self.merge_from(|| vault::read_backup(path, password))
    }
    pub fn import_uri_list(&mut self, path: &Path) -> Result<usize> {
        self.merge_from(|| vault::read_uri_list(path))
    }
    fn merge_from(&mut self, load: impl FnOnce() -> Result<Vec<Account>>) -> Result<usize> {
        if !matches!(self.mode, Mode::Open(_)) || self.idle() {
            return Err("请先解锁账户库。".into());
        }
        let incoming = load()?;
        let mut added = 0;
        self.mutate(|accounts| {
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
