use crate::incoming::{Opened, Pick};
use crate::settings;
use twinkey_core::language::text as tr;
mod account_edit;
#[path = "../../ui/advanced.rs"]
mod advanced;
mod dav;
use crate::{feedback::Toaster, platform, store::Vault};
use nsh_core::{platform::Lifecycle, prelude::*};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use twinkey_core::{
    account::{Account, Result},
    qr, vault,
};
use zeroize::Zeroizing;

use crate::theme::*;
const IDLE: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Locked,
    Home,
    Tools,
    WebDav,
    Add,
    Edit(u64),
    Delete(u64),
    Export,
    Import,
}
enum Document {
    Chosen(Pick, String),
    Opened(Opened),
}

impl Document {
    fn kind(&self) -> Pick {
        match self {
            Self::Chosen(kind, _) => *kind,
            Self::Opened(file) => file.kind,
        }
    }

    fn read(&self, password: &str) -> Result<Vec<Account>> {
        let mut bytes = match self {
            Self::Chosen(kind, uri) => platform::read_document(uri, kind.limit() as i32)?,
            Self::Opened(file) => file.read()?,
        };
        match self.kind() {
            Pick::Qr => qr::from_bytes(&bytes).map(|account| vec![account]),
            Pick::Backup => vault::read_backup_bytes(&mut bytes, password),
        }
    }
}
#[derive(Clone, Copy)]
struct Ui {
    english: Signal<bool>,
    theme: Signal<Appearance>,
    owner: Owner,
    path: Stored<PathBuf>,
    vault: Stored<Option<Vault>>,
    page: Signal<Page>,
    rev: Signal<u64>,
    time: Signal<u64>,
    toaster: Toaster,
    search: Signal<String>,
    active: Stored<Instant>,
    generation: Stored<u64>,
    busy: Signal<bool>,
    dav_task: Signal<dav::Task>,
    dav_cancel: Stored<Arc<AtomicBool>>,
    tls_ready: bool,
    document: Signal<Option<Arc<Document>>>,
    picked_icon: Stored<Option<account_edit::Picked>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn label(s: impl Into<String>, size: f32, color: AdaptiveColor, weight: FontWeight) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(color)
        .font_weight(weight)
}
fn note(s: impl Into<String>) -> Text {
    label(s, 14., MUTED, FontWeight::NORMAL)
}
fn row() -> View {
    view().flex_row().items_center()
}
fn button(name: impl Into<String>, primary: bool, action: impl Fn() + 'static) -> View {
    let name = name.into();
    view()
        .min_h(px(48.))
        .px(px(14.))
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .bg(if primary { ACCENT } else { TINT })
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(name.clone())
        .on_press(action)
        .child(label(
            name,
            15.,
            if primary { ON_ACCENT } else { ACCENT },
            FontWeight::SEMIBOLD,
        ))
}
fn field<T: AsRef<str> + From<String> + 'static>(
    u: Ui,
    title: &'static str,
    hint: &'static str,
    value: Signal<T>,
    masked: bool,
) -> View {
    input_field(
        u,
        title,
        hint,
        value,
        nsh_core::element::input().masked(masked),
    )
}

fn input_field<T: AsRef<str> + From<String> + 'static>(
    u: Ui,
    title: &'static str,
    hint: &'static str,
    value: Signal<T>,
    control: nsh_core::element::Input,
) -> View {
    view()
        .gap(px(6.))
        .child(label(title, 14., INK, FontWeight::MEDIUM))
        .child(
            control
                .h(px(52.))
                .px(px(12.))
                .bg(SURFACE)
                .rounded(px(10.))
                .border_1()
                .border_color(LINE)
                .focus(|s| s.border_color(ACCENT))
                .text_size(px(16.))
                .text_color(INK)
                .placeholder_color(|| resolved(MUTED))
                .caret_color(|| resolved(ACCENT))
                .auto_correct(false)
                .max_length(4096)
                .label(title)
                .placeholder(hint)
                .value(move || value.with(|v| v.as_ref().to_owned()))
                .on_change(move |v: &str| {
                    u.touch();
                    value.set(v.to_owned().into());
                }),
        )
}
fn secret() -> Signal<Zeroizing<String>> {
    signal(Zeroizing::new(String::new()))
}
fn panel() -> View {
    view()
        .gap(px(16.))
        .w_full()
        .max_w(px(640.))
        .p(px(20.))
        .self_center()
}
fn content(body: View) -> AnyElement {
    scroll().flex_1().child(body).into_element()
}

impl Ui {
    fn touch(self) {
        self.active.replace(Instant::now());
    }
    fn changed(self) {
        self.rev.update(|v| *v += 1);
    }
    fn go(self, page: Page) {
        if page != Page::Locked && self.vault.with(|v| v.is_none()) {
            return;
        }
        self.touch();
        dismiss_keyboard();
        self.page.set(page);
    }
    fn lock(self) {
        self.dav_cancel
            .replace(Arc::new(AtomicBool::new(false)))
            .store(true, Ordering::Relaxed);
        self.generation.with(|n| *n += 1);
        self.vault.replace(None);
        self.busy.set(false);
        self.search.set(String::new());
        self.toaster.clear();
        self.page.set(Page::Locked);
        self.changed();
    }
    fn edit<T>(self, f: impl FnOnce(&mut Vault) -> Result<T>) -> Result<T> {
        if self.active.with(|v| v.elapsed() >= IDLE) {
            self.lock();
        }
        self.touch();
        self.vault.with(|s| {
            f(s.as_mut()
                .ok_or(tr("请先解锁账户库。", "Unlock your vault first."))?)
        })
    }
    fn saved(self, result: Result<usize>, destination: Page) {
        match result {
            Ok(n) => {
                self.document.set(None);
                self.changed();
                self.go(destination);
                self.toaster.status(if n == 0 {
                    tr("账户已存在", "Account already exists").into()
                } else {
                    twinkey_core::localized_format!("已添加 {n} 个账户", "Added {n} accounts")
                });
                self.upload_pending();
            }
            Err(e) => self.toaster.show(e),
        }
    }
    fn choose(self, kind: Pick) {
        self.touch();
        self.owner.run(|| {
            spawn(async move {
                match platform::choose_document(
                    if kind == Pick::Qr { "image/*" } else { "*/*" },
                    false,
                )
                .await
                {
                    Ok(Some(uri)) if self.document.with_untracked(Option::is_none) => {
                        self.document
                            .set(Some(Arc::new(Document::Chosen(kind, uri))));
                        self.go(Page::Import);
                    }
                    Ok(_) => (),
                    Err(e) => self.toaster.show(e),
                }
            })
        });
    }
    fn receive_files(self) {
        let Some(cache) = nsh_core::cache_dir() else {
            return;
        };
        spawn(async move {
            loop {
                let paths = next_open_files().await;
                if paths.is_empty() {
                    return;
                }
                for path in paths {
                    let file = match Opened::take(&cache, &path) {
                        Ok(file) => file,
                        Err(e) => {
                            self.toaster.show(e);
                            continue;
                        }
                    };
                    if self.vault.with(|v| v.is_some()) && self.active.with(|v| v.elapsed() >= IDLE)
                    {
                        self.lock();
                    }
                    let page = self.page.get_untracked();
                    // Never replace a pending selection or interrupt an edit.
                    if self.document.with_untracked(Option::is_some)
                        || self.picked_icon.with(|p| p.is_some())
                        || !matches!(page, Page::Locked | Page::Home | Page::Tools)
                        || (page != Page::Locked && self.busy.get_untracked())
                    {
                        self.toaster.show(tr(
                            "请完成当前操作，再打开文件。",
                            "Finish the current action before opening another file.",
                        ));
                        continue;
                    }
                    self.document.set(Some(Arc::new(Document::Opened(file))));
                    if page != Page::Locked {
                        self.go(Page::Import);
                    }
                }
            }
        });
    }
    fn back(self) -> bool {
        match self.page.get_untracked() {
            Page::Locked if self.document.with_untracked(Option::is_some) => {
                self.document.set(None);
            }
            Page::Locked => return false,
            Page::Home => {
                self.lock();
                return false;
            }
            Page::Delete(id) => self.go(Page::Edit(id)),
            Page::WebDav | Page::Export => self.go(Page::Tools),
            Page::Import => {
                let external = self
                    .document
                    .with_untracked(|d| matches!(d.as_deref(), Some(Document::Opened(_))));
                self.document.set(None);
                self.go(if external { Page::Home } else { Page::Tools });
            }
            _ => self.go(Page::Home),
        }
        true
    }
}

pub fn root() -> AnyElement {
    let path = match platform::vault_path() {
        Ok(p) => p,
        Err(e) => return content(panel().child(note(e))),
    };
    let u = Ui {
        theme: crate::theme::load(&path),
        english: signal(twinkey_core::language::load(
            &path,
            locale_settings().languages.first().language(),
        )),
        owner: Owner::current(),
        path: stored(path),
        vault: stored(None),
        page: signal(Page::Locked),
        rev: signal(0),
        time: crate::otp::code_clock(),
        toaster: Toaster::new(),
        search: signal(String::new()),
        active: stored(Instant::now()),
        generation: stored(0),
        busy: signal(false),
        dav_task: signal(dav::Task::Idle),
        dav_cancel: stored(Arc::new(AtomicBool::new(false))),
        tls_ready: platform::init_tls().is_ok(),
        document: signal_with(None, SignalEquals::Never),
        picked_icon: stored(None),
    };
    let shared = computed(move || {
        if u.page.get() != Page::Home {
            return None;
        }
        u.rev.get();
        let query = u.search.get().trim().to_lowercase();
        u.vault.with(|v| {
            twinkey_core::account::shared_period(
                v.iter()
                    .flat_map(|v| v.accounts.iter())
                    .filter(|a| matches_search(a, &query))
                    .map(|a| a.period),
            )
        })
    });
    effect(move || {
        if lifecycle() == Lifecycle::Background {
            untracked(|| u.lock());
        }
    });
    u.receive_files();
    on_back_press(move || u.back());
    set_interval(Duration::from_secs(1), move || {
        if u.vault.with(|v| v.is_some()) && u.active.with(|v| v.elapsed() >= IDLE) {
            u.lock();
        }
    });
    view()
        .flex_1()
        .bg(PAPER)
        .pt(move || safe_area().top)
        .pb(move || px(safe_area().bottom.0.max(keyboard_height().0)))
        .pl(move || safe_area().left)
        .pr(move || safe_area().right)
        .child(
            row()
                .min_h(px(56.))
                .px(px(20.))
                .justify_between()
                .bg(SURFACE)
                .child(label("TwinKey", 21., ACCENT, FontWeight::BOLD))
                .child(dynamic(move || {
                    u.english.get();
                    match u.page.get() {
                        Page::Home => {
                            button(tr("设置", "Settings"), false, move || u.go(Page::Tools))
                                .into_element()
                        }
                        Page::Locked => view().into_element(),
                        _ => button(tr("返回", "Back"), false, move || {
                            u.back();
                        })
                        .into_element(),
                    }
                })),
        )
        .child(dynamic(move || {
            shared
                .get()
                .map(|period| crate::otp::refresh_bar(u.time, period, ACCENT, LINE))
        }))
        .child(dynamic(move || {
            u.english.get();
            let page = u.page.get();
            u.rev.get();
            untracked(|| match page {
                Page::Locked => unlock(u),
                Page::Home => home(u, shared),
                Page::Tools => tools(u),
                Page::WebDav => dav::page(u),
                Page::Add => add(u),
                Page::Edit(id) => account_edit::page(u, id),
                Page::Delete(id) => delete(u, id),
                Page::Export => export(u),
                Page::Import => import(u),
            })
        }))
        .child(u.toaster.host(|| 16.))
        .into_element()
}

fn unlock(u: Ui) -> AnyElement {
    let path = u.path.get();
    let new = match path.try_exists() {
        Ok(exists) => !exists,
        Err(_) => {
            return content(panel().child(note(tr("无法检查账户库。", "Cannot inspect vault."))));
        }
    };
    let password = secret();
    let confirm = secret();
    let submit = move || {
        if u.busy.get_untracked() || u.page.get_untracked() != Page::Locked {
            return;
        }
        let pass = password.get_untracked();
        if new {
            if let Err(e) = vault::validate_local_password(&pass) {
                u.toaster.show(e);
                return;
            }
            if !confirm.with_untracked(|v| v.as_str() == pass.as_str()) {
                u.toaster.show(tr(
                    "两次输入的账户库密码不一致。",
                    "Vault passwords do not match.",
                ));
                return;
            }
        }
        let path = u.path.get();
        let generation = u.generation.get();
        u.busy.set(true);
        u.toaster.clear();
        dismiss_keyboard();
        u.owner.run(|| {
            spawn(async move {
                let result = blocking(move || Vault::open(&path, &pass, new)).await;
                if generation != u.generation.get() {
                    return;
                }
                u.busy.set(false);
                match result {
                    Ok(Ok(vault)) => {
                        u.vault.replace(Some(vault));
                        u.upload_pending();
                        u.go(
                            if let Some(id) = u.picked_icon.with(|p| p.as_ref().map(|p| p.id)) {
                                Page::Edit(id)
                            } else if u.document.with_untracked(Option::is_some) {
                                Page::Import
                            } else {
                                Page::Home
                            },
                        );
                    }
                    Ok(Err(e)) => u.toaster.show(e),
                    Err(_) => u
                        .toaster
                        .show(tr("解锁中断，请重试。", "Unlock interrupted. Try again.")),
                }
            })
        });
    };
    let (password_input, confirm_input) = crate::password::inputs(new, submit);
    let mut form = panel()
        .child(when(
            move || u.document.with(Option::is_some),
            move || {
                button(tr("取消待导入的文件", "Cancel pending import"), false, move || {
                    u.document.set(None);
                })
            },
        ))
        .child(label(
            if new {
                tr("创建账户库", "Create vault")
            } else {
                tr("解锁账户库", "Unlock vault")
            },
            28.,
            INK,
            FontWeight::BOLD,
        ))
        .child(note(if new {
            tr("账户保存在此设备。请妥善保存密码，换机时用加密备份恢复。", "Accounts stay on this device. Keep your password safe and use an encrypted backup to move devices.")
        } else {
            tr("请输入此设备的账户库密码。", "Enter the vault password for this device.")
        }))
        .child(input_field(
            u,
            tr("账户库密码", "Vault password"),
            if new { tr(vault::LOCAL_PASSWORD_HINT, "At least 6 characters") } else { "" },
            password,
            password_input,
        ));
    if let Some(input) = confirm_input {
        form = form.child(input_field(
            u,
            tr("确认账户库密码", "Confirm vault password"),
            "",
            confirm,
            input,
        ));
    }
    content(form.child(dynamic(move || {
        if u.busy.get() {
            note(tr("正在解锁…", "Unlocking…")).into_element()
        } else {
            button(
                if new {
                    tr("创建并解锁", "Create and unlock")
                } else {
                    tr("解锁", "Unlock")
                },
                true,
                submit,
            )
            .into_element()
        }
    })))
}

fn matches_search(a: &Account, query: &str) -> bool {
    a.issuer.to_lowercase().contains(query) || a.name.to_lowercase().contains(query)
}

fn home(u: Ui, shared: Memo<Option<u32>>) -> AnyElement {
    let body = panel().child(
        row()
            .justify_between()
            .child(label(tr("验证码", "Codes"), 28., INK, FontWeight::BOLD))
            .child(button(tr("添加账户", "Add account"), true, move || {
                u.go(Page::Add)
            })),
    );
    if u.vault
        .with(|v| v.as_ref().is_none_or(|v| v.accounts.is_empty()))
    {
        return content(
            body.child(note(tr(
                "账户库为空。可以添加验证器密钥，也可以恢复已有备份。",
                "Your vault is empty. Add an authenticator key or restore a backup.",
            )))
            .child(button(
                tr("从备份恢复", "Restore from backup"),
                false,
                move || u.choose(Pick::Backup),
            )),
        );
    }
    content(
        body.child(field(
            u,
            tr("搜索", "Search"),
            tr("服务名称或账户名", "Service or account name"),
            u.search,
            false,
        ))
        .child(dynamic(move || {
            let query = u.search.get().trim().to_lowercase();
            let mut list = view().gap(px(8.));
            let entries = u.vault.with(|v| {
                v.as_ref()
                    .map(|v| {
                        v.accounts
                            .iter()
                            .filter(|a| matches_search(a, &query))
                            .map(|a| {
                                (
                                    a.id,
                                    a.issuer.clone(),
                                    a.name.clone(),
                                    a.favorite,
                                    a.period,
                                    a.digits,
                                    a.icon.custom.clone(),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            });
            if entries.is_empty() {
                return list.child(note(tr("没有匹配的账户。", "No matching accounts.")));
            }
            let individual = shared.get().is_none();
            for (id, issuer, name, favorite, period, digits, custom) in entries {
                let step = computed(move || u.time.get() / u64::from(period));
                let title = if favorite {
                    format!("★ {issuer}")
                } else {
                    issuer.clone()
                };
                let copy = view()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .min_h(px(72.))
                    .justify_center()
                    .role(AccessibilityRole::Button)
                    .label(twinkey_core::localized_format!(
                        "复制 {issuer} 验证码",
                        "Copy {issuer} code"
                    ))
                    .on_press(move || {
                        let result = u.edit(|v| {
                            let a = v
                                .accounts
                                .iter()
                                .find(|a| a.id == id)
                                .ok_or(tr("找不到账户。", "Account not found."))?;
                            let t = now();
                            platform::copy_code(
                                &a.code(t),
                                a.period as u32 - (t % u64::from(a.period)) as u32,
                            )?;
                            v.update(|list| {
                                let a = list
                                    .iter_mut()
                                    .find(|a| a.id == id)
                                    .ok_or(tr("找不到账户。", "Account not found."))?;
                                a.copies = a.copies.saturating_add(1);
                                Ok(())
                            })
                        });
                        match result {
                            Ok(()) => {
                                u.changed();
                                u.toaster.status(tr("验证码已复制", "Code copied"));
                            }
                            Err(e) => u.toaster.show(e),
                        }
                    })
                    .child(label(title, 17., INK, FontWeight::SEMIBOLD))
                    .child(note(name))
                    .child(crate::otp::digits(digits, 27., ACCENT, move || {
                        let seconds = step.get() * u64::from(period);
                        u.vault.with(|v| {
                            v.as_ref()
                                .and_then(|v| v.accounts.iter().find(|a| a.id == id))
                                .map(|a| a.code(seconds))
                                .unwrap_or_default()
                        })
                    }));
                list = list.child(
                    row()
                        .px(px(16.))
                        .py(px(10.))
                        .gap(px(8.))
                        .rounded(px(14.))
                        .bg(SURFACE)
                        .child(custom.as_ref().map(account_edit::image))
                        .child(copy)
                        .child(button(tr("管理", "Manage"), false, move || {
                            u.go(Page::Edit(id))
                        }))
                        .child(individual.then(|| {
                            crate::otp::refresh_bar(u.time, period, ACCENT, LINE)
                                .absolute()
                                .left(px(16.))
                                .bottom(px(4.))
                                .w(px(64.))
                        })),
                );
            }
            list
        })),
    )
}

fn tools(u: Ui) -> AnyElement {
    let backup = tr("WebDAV 自动备份", "WebDAV automatic backup");
    let export = tr("导出加密备份", "Export encrypted backup");
    let restore = tr("从备份恢复", "Restore from backup");
    let lock = tr("立即锁定", "Lock now");
    content(
        panel()
            .child(preferences(u))
            .child(settings::section(
                tr("备份与恢复", "Backup and restore"),
                view()
                    .child(settings::entry(backup, "", backup, move || {
                        u.go(Page::WebDav)
                    }))
                    .child(settings::divider())
                    .child(settings::entry(export, "", export, move || {
                        u.go(Page::Export)
                    }))
                    .child(settings::divider())
                    .child(settings::entry(restore, "", restore, move || {
                        u.choose(Pick::Backup)
                    })),
            ))
            .child(settings::section(
                tr("安全", "Security"),
                view().child(settings::entry(lock, "", lock, move || u.lock())),
            ))
            .child(settings::about(settings::version(), u.toaster)),
    )
}
fn add(u: Ui) -> AnyElement {
    let issuer = signal(String::new());
    let name = signal(String::new());
    let seed = secret();
    let advanced = signal(false);
    let parameters = advanced::Parameters::new();
    let uri = secret();
    let by_link = signal(false);
    content(
        panel()
            .child(label(
                tr("添加账户", "Add account"),
                28.,
                INK,
                FontWeight::BOLD,
            ))
            .child(
                row()
                    .gap(px(8.))
                    .child(button(
                        tr("手动输入", "Manual entry"),
                        false,
                        move || by_link.set(false),
                    ))
                    .child(button(
                        tr("账户链接", "Account link"),
                        false,
                        move || by_link.set(true),
                    )),
            )
            .child(dynamic(move || {
                if by_link.get() {
                    view().gap(px(16.)).child(field(
                        u,
                        tr("账户链接", "Account link"),
                        "otpauth://totp/…",
                        uri,
                        true,
                    ))
                } else {
                    view()
                        .gap(px(16.))
                        .child(field(
                            u,
                            tr("服务名称", "Service name"),
                            tr("例如 GitHub", "e.g. GitHub"),
                            issuer,
                            false,
                        ))
                        .child(field(
                            u,
                            tr("账户名", "Account name"),
                            tr("邮箱或用户名", "Email or username"),
                            name,
                            false,
                        ))
                        .child(field(
                            u,
                            tr("验证器密钥", "Authenticator key"),
                            tr("Base32 密钥", "Base32 key"),
                            seed,
                            true,
                        ))
                        .child(
                            button(tr("高级参数", "Advanced options"), false, move || {
                                u.touch();
                                advanced.update(|v| *v = !*v);
                            })
                            .accessibility_state(move || {
                                nsh_core::AccessibilityState {
                                    expanded: Some(advanced.get()),
                                    ..Default::default()
                                }
                            }),
                        )
                        .child(when(
                            move || advanced.get(),
                            move || {
                                parameters.controls(move || {
                                    u.touch();
                                    true
                                })
                            },
                        ))
                }
            }))
            .child(button(
                tr("保存账户", "Save account"),
                true,
                move || {
                    let parsed = if by_link.get_untracked() {
                        uri.with_untracked(|v| Account::from_uri(v))
                    } else {
                        let Some((hash, digits, seconds)) = parameters.read(advanced) else {
                            return;
                        };
                        seed.with_untracked(|s| {
                            Account::manual(
                                &issuer.get_untracked(),
                                &name.get_untracked(),
                                s,
                                hash,
                                digits,
                                seconds,
                            )
                        })
                    };
                    u.saved(
                        parsed.and_then(|a| u.edit(|v| v.merge(vec![a], true))),
                        Page::Home,
                    );
                },
            ))
            .child(button(
                tr("从二维码图片添加", "Add from QR image"),
                false,
                move || u.choose(Pick::Qr),
            )),
    )
}

fn delete(u: Ui, id: u64) -> AnyElement {
    let service = u.vault.with(|v| {
        v.as_ref()
            .and_then(|v| v.accounts.iter().find(|a| a.id == id))
            .map(|a| a.issuer.clone())
            .unwrap_or_default()
    });
    content(
        panel()
            .child(label(
                tr("删除账户？", "Delete account?"),
                28.,
                INK,
                FontWeight::BOLD,
            ))
            .child(note(twinkey_core::localized_format!(
                "删除后，此设备将无法为 {service} 生成验证码。",
                "This device will stop generating codes for {service}."
            )))
            .child(button(
                tr("保留账户", "Keep account"),
                true,
                move || u.go(Page::Edit(id)),
            ))
            .child(button(
                tr("确认删除", "Confirm deletion"),
                false,
                move || match u.edit(|v| {
                    v.update(|list| {
                        list.retain(|a| a.id != id);
                        Ok(())
                    })
                }) {
                    Ok(()) => u.go(Page::Home),
                    Err(e) => u.toaster.show(e),
                },
            )),
    )
}

fn export(u: Ui) -> AnyElement {
    let password = secret();
    let confirm = secret();
    content(
        panel()
            .child(label(tr("导出加密备份", "Export encrypted backup"), 28., INK, FontWeight::BOLD))
            .child(note(
                tr("这份备份可在 TwinKey 的 Android 和 Windows 版恢复。请单独保存备份密码。", "Restore this backup with TwinKey for Android or Windows. Keep the backup password separately."),
            ))
            .child(field(
                u,
                tr("备份密码", "Backup password"),
                tr(vault::BACKUP_PASSWORD_HINT, "At least 8 characters"),
                password,
                true,
            ))
            .child(field(u, tr("确认备份密码", "Confirm backup password"), "", confirm, true))
            .child(button(tr("选择保存位置", "Choose save location"), true, move || {
                if u.busy.get_untracked() {
                    return;
                }
                let pass = password.get_untracked();
                if let Err(e) = vault::validate_backup_password(&pass) {
                    u.toaster.show(e);
                    return;
                }
                if !confirm.with_untracked(|c| c.as_str() == pass.as_str()) {
                    u.toaster.show(tr("两次输入的备份密码不一致。", "Backup passwords do not match."));
                    return;
                }
                let rows = match u.edit(|v| Ok(v.accounts.clone())) {
                    Ok(rows) => rows,
                    Err(e) => {
                        u.toaster.show(e);
                        return;
                    }
                };
                let generation = u.generation.get();
                u.busy.set(true);
                u.toaster.status(tr("正在加密备份…", "Encrypting backup…"));
                dismiss_keyboard();
                u.owner.run(|| {
                    spawn(async move {
                        let result = blocking(move || vault::Key::create(&pass)?.seal(&rows)).await;
                        if generation != u.generation.get() {
                            return;
                        }
                        u.busy.set(false);
                        if u.page.get_untracked() != Page::Export {
                            return;
                        }
                        let sealed = match result {
                            Ok(Ok(data)) => data,
                            Ok(Err(e)) => {
                                u.toaster.show(e);
                                return;
                            }
                            Err(_) => {
                                u.toaster.show(tr("备份中断，请重试。", "Backup interrupted. Try again."));
                                return;
                            }
                        };
                        // Only ciphertext crosses the switch to the system file chooser.
                        u.busy.set(true);
                        u.toaster.clear();
                        let res = match platform::choose_document("application/octet-stream", true)
                            .await
                        {
                            Ok(Some(uri)) => platform::write_document(&uri, &sealed).map(|()| true),
                            Ok(None) => Ok(false),
                            Err(e) => Err(e),
                        };
                        u.busy.set(false);
                        match res {
                            Ok(true) => {
                                u.go(Page::Tools);
                                u.toaster.status(tr("加密备份已保存", "Encrypted backup saved"));
                            }
                            Ok(false) => (),
                            Err(e) => u.toaster.show(e),
                        }
                    })
                });
            })),
    )
}

fn import(u: Ui) -> AnyElement {
    let Some(document) = u.document.get_untracked() else {
        return content(panel().child(note(tr("请重新选择文件。", "Select the file again."))));
    };
    let kind = document.kind();
    let password = secret();
    let mut form = panel().child(label(
        if kind == Pick::Qr {
            tr("导入二维码", "Import QR code")
        } else {
            tr("恢复账户", "Restore accounts")
        },
        28.,
        INK,
        FontWeight::BOLD,
    ));
    if let Document::Opened(file) = document.as_ref() {
        let name = &file.name;
        form = form
            .child(note(twinkey_core::localized_format!(
                "来自其他应用的文件「{name}」。请确认来源可信后再导入。",
                "Another app opened “{name}”. Import only if you trust its source."
            )))
            .child(button(
                tr("取消导入", "Cancel import"),
                false,
                move || {
                    u.back();
                },
            ));
    }
    if kind == Pick::Backup {
        form = form
            .child(note(tr(
                "输入导出时设置的备份密码。恢复将跳过重复账号。",
                "Enter the password used to export the backup. Duplicate accounts are skipped.",
            )))
            .child(field(
                u,
                tr("备份密码", "Backup password"),
                tr(
                    "无密码的 2FAS 文件可留空",
                    "Optional for unprotected 2FAS files",
                ),
                password,
                true,
            ));
    }
    content(form.child(button(
        if kind == Pick::Qr {
            tr("读取并添加账户", "Read and add account")
        } else {
            tr("恢复到账户库", "Restore to vault")
        },
        true,
        move || {
            if u.busy.get_untracked() || u.page.get_untracked() != Page::Import {
                return;
            }
            u.touch();
            let stamp = u.generation.get();
            let selected = document.clone();
            let source = document.clone();
            let password = password.get_untracked();
            u.busy.set(true);
            u.toaster.status(tr("正在读取文件…", "Reading file…"));
            u.owner.run(|| {
                spawn(async move {
                    let result = blocking(move || source.read(&password)).await;
                    if stamp != u.generation.get() {
                        return;
                    }
                    u.busy.set(false);
                    if u.page.get_untracked() != Page::Import
                        || !u.document.with_untracked(|current| {
                            current.as_ref().is_some_and(|d| Arc::ptr_eq(d, &selected))
                        })
                    {
                        return;
                    }
                    let rows = result
                        .map_err(|_| tr("读取文件中断。", "File read interrupted.").to_string())
                        .and_then(|r| r);
                    u.saved(rows.and_then(|a| u.edit(|v| v.merge(a, true))), Page::Home);
                })
            });
        },
    )))
}

fn set_language(u: Ui, next: bool) {
    let saved = u.path.with(|p| twinkey_core::language::save(p, next));
    if saved.is_ok() {
        u.english.set(next);
    } else {
        u.toaster.show(tr(
            "无法保存语言偏好。",
            "Could not save language preference.",
        ));
    }
}

fn preferences(u: Ui) -> View {
    settings::preferences(
        u.english,
        move |next| set_language(u, next),
        u.theme,
        move |mode| {
            let saved = u.path.with(|p| crate::theme::save(p, mode));
            if saved.is_ok() {
                u.theme.set(mode);
            } else {
                u.toaster.show(tr(
                    "无法保存外观偏好。",
                    "Could not save appearance preference.",
                ));
            }
        },
    )
}
