use crate::{
    account::{Account, Hash, Result},
    design::*,
    feedback::Toaster,
    logos::{self, Logos},
    qr,
    session::{Mode, Session},
    vault::{self, LocalFile},
};
#[cfg(windows)]
use crate::{
    system_auth::{self, Challenge, HelloProof},
    updates,
};
use nsh_core::element::{
    ContextMenuEvent,
    desktop::{MenuItem, popup_menu_at},
    input,
};
use nsh_core::prelude::*;
#[cfg(windows)]
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use twinkey_core::icon::{CustomIcon, ICON_SIDE};
mod dav;

#[derive(Clone, PartialEq)]
enum Page {
    Home,
    Vault,
    VaultPassword,
    Export,
    WebDav,
    Unlock,
    NewVault,
    Add,
    Edit(u64),
    Delete { id: u64, from_editor: bool },
    Restore(PathBuf),
}

#[cfg(windows)]
#[derive(Clone, PartialEq)]
enum UpdateStatus {
    Unchecked,
    Checking,
    Current,
    Available(Box<nsh_updater::Available>),
    Updating,
    Installed(String),
    Failed,
}

#[derive(Clone, Copy)]
struct Ui {
    owner: Owner,
    session: Stored<Session>,
    logos: Stored<Logos>,
    logo_revision: Signal<u64>,
    page: Signal<Page>,
    revision: Signal<u64>,
    time: Signal<u64>,
    search: Signal<String>,
    toaster: Toaster,
    #[cfg(windows)]
    verification: Stored<Option<Receiver<Result<(Option<Challenge>, HelloProof)>>>>,
    #[cfg(windows)]
    verifying: Signal<bool>,
    #[cfg(windows)]
    update: Signal<UpdateStatus>,
    #[cfg(windows)]
    update_progress: Signal<updates::Progress>,
    dav_task: Signal<dav::Task>,
    dav_cancelled: Stored<Arc<AtomicBool>>,
}

impl Ui {
    fn show_unlock(self, _prompt_hello: bool) {
        #[cfg(windows)]
        if self.verifying.get_untracked() {
            return;
        }
        match self.session.with(Session::begin_unlock) {
            Ok(LocalFile::New) => self.page.set(Page::NewVault),
            // Remount even when already here to erase a partial password on lock.
            Ok(LocalFile::Password(_)) => self.page.update(|page| *page = Page::VaultPassword),
            #[cfg(windows)]
            Ok(LocalFile::Hello(challenge)) => {
                self.page.set(Page::Unlock);
                if _prompt_hello {
                    self.begin_hello(Some(challenge));
                }
            }
            Err(error) => {
                self.page.set(Page::Unlock);
                self.toaster.show(error);
            }
        }
    }

    #[cfg(windows)]
    fn begin_hello(self, saved: Option<Challenge>) {
        if self.verifying.get_untracked() || !self.session.with(|s| matches!(s.mode, Mode::Locked))
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.toaster.clear();
        let worker = std::thread::Builder::new()
            .name("windows-auth".into())
            .spawn(move || {
                let _ = tx.send(system_auth::sign(saved).map(|proof| (saved, proof)));
            });
        if worker.is_err() {
            self.toaster.show("无法启动 Windows 身份验证，请重试。");
            return;
        }
        self.verification.replace(Some(rx));
        self.verifying.set(true);
    }
    #[cfg(windows)]
    fn poll_unlock(self) {
        let result = self
            .verification
            .with(|pending| match pending.as_ref()?.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("验证中断，请重试。".into())),
            });
        let Some(result) = result else { return };
        self.verification.replace(None);
        self.verifying.set(false);
        if !matches!(self.page.get_untracked(), Page::Unlock | Page::NewVault) {
            return;
        }
        match result.and_then(|(saved, proof)| self.session.with(|s| s.finish_hello(saved, proof)))
        {
            Ok(()) => {
                self.go(Page::Home);
                self.upload_pending();
            }
            Err(error) => self.toaster.show(error),
        }
    }
    fn touch(self) -> bool {
        if self.session.with(|s| s.idle()) {
            self.lock();
            return false;
        }
        self.session.with(|s| s.active = Instant::now());
        true
    }
    fn lock(self) {
        self.dav_cancelled.with(|flag| {
            flag.store(true, Ordering::Relaxed);
            *flag = Arc::default();
        });
        #[cfg(windows)]
        {
            self.verification.replace(None);
            self.verifying.set(false);
        }
        self.session.with(|s| s.lock());
        self.search.set(String::new());
        self.toaster.clear();
        self.show_unlock(false);
    }
    fn go(self, page: Page) {
        if self.touch()
            && self.session.with(|s| match page {
                Page::Unlock | Page::NewVault => matches!(s.mode, Mode::Locked),
                Page::VaultPassword => matches!(s.mode, Mode::Password(_)),
                _ => matches!(s.mode, Mode::Open(_)),
            })
        {
            #[cfg(windows)]
            let check_on_open = page == Page::Home
                && self
                    .update
                    .with_untracked(|s| matches!(s, UpdateStatus::Unchecked));
            self.page.set(page);
            #[cfg(windows)]
            if check_on_open {
                self.check_update(false);
            }
        }
    }
    #[cfg(windows)]
    fn check_update(self, manual: bool) {
        if !self.update.with_untracked(|s| {
            matches!(
                s,
                UpdateStatus::Unchecked | UpdateStatus::Current | UpdateStatus::Failed
            )
        }) {
            return;
        }
        self.update.set(UpdateStatus::Checking);
        // The job belongs to the window so navigating away or locking cannot orphan its status.
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(updates::check)
                    .await
                    .unwrap_or_else(|_| Err("更新检查中断，请重试。".into()));
                let status = match result {
                    Ok(Some(update)) => {
                        if self.page.get_untracked() == Page::Home {
                            self.toaster.show(format!(
                                "TwinKey {} 可更新，请在「账户库」中查看。",
                                update.version
                            ));
                        }
                        UpdateStatus::Available(Box::new(update))
                    }
                    Ok(None) => {
                        if manual && self.page.get_untracked() == Page::Vault {
                            self.toaster.show("已是最新版本。");
                        }
                        UpdateStatus::Current
                    }
                    Err(error) => {
                        if manual && self.page.get_untracked() == Page::Vault {
                            self.toaster.show(error);
                        }
                        UpdateStatus::Failed
                    }
                };
                self.update.set(status);
            });
        });
    }
    #[cfg(windows)]
    fn install_update(self) {
        if !self.touch() || self.page.get_untracked() != Page::Vault {
            return;
        }
        let UpdateStatus::Available(update) = self.update.get_untracked() else {
            return;
        };
        let version = update.version.clone();
        // Restart from the original path after the installer replaces the running binary.
        nsh_core::restart::remember_program();
        self.update_progress.set(updates::Progress::Connecting);
        self.update.set(UpdateStatus::Updating);
        self.owner.run(|| {
            spawn(async move {
                // Keep only the latest sample if the download outpaces rendering.
                let (tx, mut rx) = tokio::sync::watch::channel(updates::Progress::Connecting);
                let job = blocking(move || {
                    updates::install(&update, |progress| {
                        let _ = tx.send(progress);
                    })
                });
                while rx.changed().await.is_ok() {
                    self.update_progress.set(*rx.borrow_and_update());
                }
                let result = job
                    .await
                    .unwrap_or_else(|_| Err("安装更新中断，请重新检查。".into()));
                let status = match result {
                    Ok(()) => UpdateStatus::Installed(version),
                    Err(error) => {
                        if matches!(self.page.get_untracked(), Page::Home | Page::Vault) {
                            self.toaster.show(error);
                        }
                        UpdateStatus::Failed
                    }
                };
                self.update.set(status);
            });
        });
    }
    fn changed(self) {
        self.revision.update(|r| *r += 1);
    }
    fn commit(self, result: Result<()>, destination: Page) {
        match result {
            Ok(()) => {
                self.changed();
                self.go(destination);
            }
            Err(e) => self.toaster.show(e),
        }
    }
}

#[cfg(windows)]
pub fn title_bar() -> View {
    let minimize = nsh_core::element::desktop::current_window();
    let close = minimize.clone();
    let button = |glyph, hover| {
        center()
            .w(px(44.))
            .h(px(36.))
            .hover(move |s| s.bg(rgb(hover)))
            .child(icon(glyph, 14., ACCENT_DARK))
    };
    row()
        .h(px(36.))
        .flex_shrink_0()
        .bg(rgb(HEADER))
        .child(
            row()
                .flex_1()
                .h(px(36.))
                .pl(px(18.))
                .gap(px(7.))
                .window_drag(true)
                .child(brand_icon(18.))
                .child(label("TwinKey", 14., ACCENT_DARK, FontWeight::NORMAL)),
        )
        .child(clickable(
            button("minimize", PRESSED),
            "最小化",
            move || minimize.minimize(),
        ))
        .child(clickable(
            button("close", 0xf6cecc),
            "关闭窗口",
            move || close.close(),
        ))
}

pub fn root() -> AnyElement {
    let session = match Session::start() {
        Ok(s) => s,
        Err(e) => {
            return view()
                .p(px(24.))
                .gap(px(12.))
                .child(label("无法打开账户库", 24., INK, FontWeight::SEMIBOLD))
                .child(text(e))
                .into_element();
        }
    };
    #[cfg(windows)]
    crate::update_install::cleanup();
    let logos = Logos::new(session.location.file.with_file_name("icons"));
    let u = Ui {
        owner: Owner::current(),
        session: stored(session),
        logos: stored(logos),
        logo_revision: signal(0),
        page: signal(Page::Unlock),
        revision: signal(0),
        time: crate::otp::code_clock(),
        search: signal(String::new()),
        toaster: Toaster::new(),
        #[cfg(windows)]
        verification: stored(None),
        #[cfg(windows)]
        verifying: signal(false),
        #[cfg(windows)]
        update: signal(UpdateStatus::Unchecked),
        #[cfg(windows)]
        update_progress: signal(updates::Progress::Connecting),
        dav_task: signal(dav::Task::Idle),
        dav_cancelled: stored(Arc::default()),
    };
    set_timeout(Duration::from_millis(120), move || {
        if u.page.get_untracked() == Page::Unlock {
            u.show_unlock(true);
        }
    });
    // Visible tiles retry after the network returns, even if the list has not changed.
    set_interval(Duration::from_secs(90), move || {
        u.logo_revision.update(|n| *n += 1)
    });
    set_interval(Duration::from_millis(250), move || {
        if u.logos.with(Logos::poll) {
            u.logo_revision.update(|n| *n += 1);
        }
        #[cfg(windows)]
        u.poll_unlock();
        u.session.with(|s| s.clear_clipboard(false));
        if u.session.with(|s| s.idle()) {
            u.lock();
        }
    });
    on_key("ctrl+l", move |_| {
        #[cfg(windows)]
        if u.verifying.get_untracked() {
            u.lock();
            return;
        }
        if u.session.with(|s| !matches!(s.mode, Mode::Locked)) {
            u.lock()
        }
    });
    view()
        .flex_1()
        .bg(rgb(PAPER))
        .child(dynamic(move || {
            let page = u.page.get();
            untracked(|| match page {
                Page::Home => home(u),
                Page::Vault => vault_page(u),
                Page::VaultPassword => vault_password_page(u),
                Page::Export => export_page(u),
                Page::WebDav => dav::page(u),
                Page::Unlock => auth(u, false),
                Page::NewVault => auth(u, true),
                Page::Add => editor(u, None),
                Page::Edit(id) => editor(u, Some(id)),
                Page::Delete { id, from_editor } => confirm_delete(u, id, from_editor),
                Page::Restore(path) => restore_page(u, path),
            })
        }))
        .child(when(
            move || matches!(u.page.get(), Page::Home | Page::Vault),
            move || footer(u),
        ))
        .child(u.toaster.host(move || {
            if matches!(u.page.get(), Page::Home | Page::Vault) {
                64.
            } else {
                16.
            }
        }))
        .into_element()
}

fn footer(u: Ui) -> View {
    let mut bar = row()
        .bg(rgb(WHITE))
        .border_t_1()
        .border_color(rgb(LINE))
        .h(px(51.))
        .flex_shrink_0();
    for (target, glyph, title) in [
        (Page::Home, "codes", "验证码"),
        (Page::Vault, "vault", "账户库"),
    ] {
        let check = target.clone();
        bar = bar.child(dynamic(move || {
            let active = u.page.get() == check;
            let color = if active { ACCENT } else { MUTED };
            let target = target.clone();
            clickable(
                row()
                    .flex_1()
                    .justify_center()
                    .h(px(48.))
                    .gap(px(7.))
                    .hover(|s| s.bg(rgb(PAPER)))
                    .child(icon(glyph, 17., color))
                    .child(label(
                        title,
                        13.,
                        color,
                        if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        },
                    )),
                title,
                move || u.go(target.clone()),
            )
        }));
    }
    bar
}

fn home(u: Ui) -> AnyElement {
    let empty = computed(move || {
        u.revision.get();
        u.session.with(|s| s.accounts.is_empty())
    });
    dynamic(move || home_content(u, empty.get())).into_element()
}

fn home_content(u: Ui, empty: bool) -> AnyElement {
    if empty {
        return view()
            .flex_1()
            .child(
                center()
                    .flex_1()
                    .gap(px(16.))
                    .child(
                        center()
                            .w(px(64.))
                            .h(px(64.))
                            .rounded(px(16.))
                            .bg(rgb(TINT))
                            .child(icon("codes", 28., ACCENT)),
                    )
                    .child(label("尚无账户", 21., INK, FontWeight::SEMIBOLD))
                    .child(primary("添加账户", move || u.go(Page::Add)))
                    .child(secondary("从备份恢复", move || choose_backup(u))),
            )
            .into_element();
    }
    let shared = computed(move || {
        u.revision.get();
        let query = u.search.get().trim().to_lowercase();
        u.session.with(|s| {
            crate::account::shared_period(
                s.accounts
                    .iter()
                    .filter(|a| a.issuer.to_lowercase().contains(&query))
                    .map(|a| a.period),
            )
        })
    });
    let search = row()
        .flex_1()
        .min_w(px(0.))
        .h(px(37.))
        .gap(px(9.))
        .px(px(11.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(FIELD_BORDER))
        .focus_within(|s| s.border_color(rgb(ACCENT)))
        .bg(rgb(WHITE))
        .child(icon("search", 15., MUTED))
        .child(
            input()
                .flex_1()
                .min_w(px(0.))
                .h(px(34.))
                .font_family("system-ui")
                .text_size(px(14.))
                .text_color(rgb(INK))
                .placeholder_color(rgb(MUTED))
                .caret_color(rgb(ACCENT))
                .selection_color(rgb(PRESSED))
                .label("搜索服务名称")
                .placeholder("搜索服务名称")
                .value(move || u.search.get())
                .on_change(move |v: &str| {
                    if u.touch() {
                        u.search.set(v.into())
                    }
                }),
        );
    let add = clickable(
        row()
            .flex_shrink_0()
            .h(px(37.))
            .px(px(12.))
            .gap(px(5.))
            .rounded(px(7.))
            .bg(rgb(ACCENT))
            .hover(|s| s.bg(rgb(ACCENT_DARK)))
            .child(icon("plus", 15., WHITE))
            .child(label("添加账户", 13., WHITE, FontWeight::NORMAL)),
        "添加账户",
        move || u.go(Page::Add),
    );
    view()
        .flex_1()
        .child(
            row()
                .flex_shrink_0()
                .bg(rgb(HEADER))
                .p(px(12.))
                .gap(px(10.))
                .child(search)
                .child(add),
        )
        .child(dynamic(move || {
            shared
                .get()
                .map(|period| crate::otp::refresh_bar(u.time, period, ACCENT, LINE))
        }))
        .child(scroll().flex_1().child(dynamic(move || {
            u.revision.get();
            let individual = shared.get().is_none();
            let query = u.search.get().trim().to_lowercase();
            let rows = u.session.with(|s| {
                s.accounts
                    .iter()
                    .filter(|a| a.issuer.to_lowercase().contains(&query))
                    .map(|a| account_row(u, a, individual))
                    .collect::<Vec<_>>()
            });
            if rows.is_empty() {
                center()
                    .py(px(47.))
                    .child(label("没有匹配的服务", 16., MUTED, FontWeight::NORMAL))
            } else {
                view()
                    .mt(px(8.))
                    .mx(px(12.))
                    .rounded(px(10.))
                    .bg(rgb(WHITE))
                    .overflow_hidden()
                    .children(rows)
            }
        })))
        .into_element()
}

fn account_logo(u: Ui, issuer: &str, custom: Option<&CustomIcon>) -> View {
    if let Some(icon) = custom {
        let src = nsh_core::element::ImageSrc::rgba(ICON_SIDE, ICON_SIDE, icon.pixels.clone());
        return tile(nsh_core::element::image(src).w(px(28.)).h(px(28.)));
    }
    let key = logos::brand_key(issuer);
    let initial = issuer.chars().next().unwrap_or('T').to_string();
    tile(dynamic(move || {
        u.logo_revision.get();
        if let Some(src) = key
            .as_ref()
            .and_then(|k| u.logos.with(|logos| logos.image(k)))
        {
            nsh_core::element::image(src)
                .w(px(24.))
                .h(px(24.))
                .into_element()
        } else {
            label(initial.clone(), 19., ACCENT, FontWeight::SEMIBOLD).into_element()
        }
    }))
}

fn account_row(u: Ui, a: &Account, individual: bool) -> View {
    let logo = account_logo(u, &a.issuer, a.icon.custom.as_ref());
    let id = a.id;
    let period = a.period;
    let digits = a.digits;
    let details = view()
        .flex_1()
        .min_w(px(0.))
        .gap(px(2.))
        .child(label(a.issuer.clone(), 15., INK, FontWeight::NORMAL).number_of_lines(1))
        .child(label(a.name.clone(), 12., MUTED, FontWeight::NORMAL).number_of_lines(1));
    let account = a.clone();
    let step = computed(move || u.time.get() / u64::from(period));
    let number = crate::otp::digits(
        digits,
        if digits == 8 { 20. } else { 23. },
        INK,
        move || account.code(step.get() * u64::from(period)),
    );
    let favorite = a.favorite;
    clickable(
        row()
            .flex_shrink_0()
            .min_w(px(0.))
            .h(px(60.))
            .px(px(12.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgb(LINE))
            .hover(|s| s.bg(rgb(TINT)))
            .active(|s| s.bg(rgb(PRESSED)))
            .child(logo)
            .child(details)
            .child(number)
            .child(individual.then(|| {
                crate::otp::refresh_bar(u.time, period, ACCENT, LINE)
                    .absolute()
                    .right(px(12.))
                    .bottom(px(4.))
                    .w(px(64.))
            })),
        format!("复制 {} 验证码", a.issuer),
        move || {
            if !u.touch() {
                return;
            }
            match u.session.with(|s| s.copy(id)) {
                Ok(()) => {
                    u.changed();
                    u.toaster.show("已复制验证码");
                }
                Err(e) => u.toaster.show(e),
            }
        },
    )
    .on_context_menu(move |event: &ContextMenuEvent| {
        if !u.touch() {
            return;
        }
        let _ = popup_menu_at(
            vec![
                MenuItem::new("编辑账户").on_select(move || u.go(Page::Edit(id))),
                MenuItem::new(if favorite {
                    "取消收藏"
                } else {
                    "加入收藏"
                })
                .on_select(move || {
                    if !u.touch() {
                        return;
                    }
                    let result = u.session.with(|s| {
                        s.mutate(|list| {
                            let account =
                                list.iter_mut().find(|a| a.id == id).ok_or("找不到账户。")?;
                            account.favorite = !favorite;
                            Ok(())
                        })
                    });
                    u.commit(result, Page::Home);
                }),
                MenuItem::separator(),
                MenuItem::new("删除账户…").on_select(move || {
                    u.go(Page::Delete {
                        id,
                        from_editor: false,
                    })
                }),
            ],
            event.page_position,
        );
    })
}

fn sheet(u: Ui, title: &'static str, back: Page, body: View) -> AnyElement {
    let bar = row()
        .h(px(52.))
        .gap(px(9.))
        .px(px(12.))
        .bg(rgb(HEADER))
        .child(clickable(
            center()
                .w(px(32.))
                .h(px(34.))
                .rounded(px(6.))
                .hover(|s| s.bg(rgb(PRESSED)))
                .child(icon("back", 19., ACCENT_DARK)),
            "返回",
            move || u.go(back.clone()),
        ));
    view()
        .flex_1()
        .child(bar.child(label(title, 17., ACCENT_DARK, FontWeight::SEMIBOLD)))
        .child(scroll().flex_1().child(body.p(px(22.)).gap(px(16.))))
        .into_element()
}

fn field<T: AsRef<str> + From<String> + 'static>(
    u: Ui,
    title: &'static str,
    hint: &'static str,
    value: Signal<T>,
    masked: bool,
) -> View {
    input_field(u, title, hint, value, input().masked(masked))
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
        .child(label(title, 13., INK, FontWeight::NORMAL))
        .child(
            control
                .h(px(41.))
                .px(px(11.))
                .bg(rgb(WHITE))
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(FIELD_BORDER))
                .focus(|s| s.border_color(rgb(ACCENT)))
                .font_family("system-ui")
                .text_size(px(14.))
                .text_color(rgb(INK))
                .placeholder_color(rgb(MUTED))
                .caret_color(rgb(ACCENT))
                .selection_color(rgb(PRESSED))
                .placeholder(hint)
                .label(title)
                .auto_correct(false)
                .max_length(4096)
                .value(move || value.with(|v| v.as_ref().to_owned()))
                .on_change(move |v: &str| {
                    if u.touch() {
                        value.set(T::from(v.to_owned()))
                    }
                }),
        )
}
fn note(value: impl Into<String>) -> Text {
    label(value, 13., MUTED, FontWeight::NORMAL)
}

fn auth(u: Ui, new_vault: bool) -> AnyElement {
    center()
        .flex_1()
        .px(px(28.))
        .gap(px(18.))
        .child(dynamic(move || {
            #[cfg(windows)]
            if u.verifying.get() {
                return note("正在验证 Windows Hello…").into_element();
            }
            if new_vault {
                let methods = view()
                    .w_full()
                    .gap(px(18.))
                    .child(label("设置账户库解锁方式", 24., INK, FontWeight::BOLD))
                    .child(primary("设置账户库密码", move || {
                        match u.session.with(Session::setup_password) {
                            Ok(()) => u.go(Page::VaultPassword),
                            Err(error) => u.toaster.show(error),
                        }
                    }));
                #[cfg(windows)]
                let methods = methods.child(secondary("使用 Windows Hello", move || {
                    u.begin_hello(None)
                }));
                return methods.into_element();
            }
            primary("解锁账户库", move || u.show_unlock(true)).into_element()
        }))
        .into_element()
}

fn vault_password_page(u: Ui) -> AnyElement {
    let setup = u.session.with(|s| matches!(s.mode, Mode::Password(None)));
    let (title, help, action) = if setup {
        (
            "设置账户库密码",
            "每次解锁都需要这个独立密码。请保存好，忘记后需要从加密备份恢复。",
            "保存并解锁",
        )
    } else {
        ("解锁账户库", "请输入此账户库的密码。", "解锁")
    };
    let password = signal(zeroize::Zeroizing::new(String::new()));
    let confirm = signal(zeroize::Zeroizing::new(String::new()));
    let submit = move || {
        if !u.touch() || u.page.get_untracked() != Page::VaultPassword {
            return;
        }
        let result = password.with_untracked(|p| {
            u.session.with(|s| {
                confirm.with_untracked(|c| s.unlock_password(p, setup.then_some(c.as_str())))
            })
        });
        match result {
            Ok(()) => {
                u.changed();
                u.go(Page::Home);
                u.upload_pending();
            }
            Err(e) => u.toaster.show(e),
        }
    };
    let (password_input, confirm_input) = crate::password::inputs(setup, submit);
    let mut form = view()
        .px(px(28.))
        .pt(px(54.))
        .gap(px(18.))
        .child(label(title, 26., INK, FontWeight::BOLD))
        .child(note(help))
        .child(input_field(
            u,
            "账户库密码",
            if setup {
                vault::LOCAL_PASSWORD_HINT
            } else {
                ""
            },
            password,
            password_input,
        ));
    if let Some(input) = confirm_input {
        form = form.child(input_field(u, "确认账户库密码", "", confirm, input));
    }
    form = form.child(primary(action, submit));
    if setup {
        form = form.child(secondary("返回", move || u.lock()));
    }
    scroll().flex_1().child(form).into_element()
}

fn export_page(u: Ui) -> AnyElement {
    let password = signal(String::new());
    let confirm = signal(String::new());
    let body = view()
        .child(note("在其他设备恢复这份备份时，需要此密码。"))
        .child(field(
            u,
            "备份密码",
            vault::BACKUP_PASSWORD_HINT,
            password,
            true,
        ))
        .child(field(u, "确认备份密码", "", confirm, true))
        .child(primary("保存加密备份", move || {
            if !u.touch() {
                return;
            }
            if let Err(error) = password.with_untracked(|p| vault::validate_backup_password(p)) {
                u.toaster.show(error);
                return;
            }
            if !password.with_untracked(|p| confirm.with_untracked(|c| p == c)) {
                u.toaster.show("两次输入的备份密码不一致。");
                return;
            }
            let Some(path) = rfd::FileDialog::new()
                .set_title("导出加密备份")
                .add_filter("TwinKey 加密备份", &["twinkey"])
                .set_file_name("TwinKey-backup.twinkey")
                .save_file()
            else {
                return;
            };
            if !u.touch() || u.page.get_untracked() != Page::Export {
                return;
            }
            let result = password.with_untracked(|p| u.session.with(|s| s.export(&path, p)));
            match result {
                Ok(()) => {
                    password.set(String::new());
                    confirm.set(String::new());
                    u.go(Page::Vault);
                    u.toaster.show("加密备份已保存");
                }
                Err(error) => u.toaster.show(error),
            }
        }));
    sheet(u, "导出加密备份", Page::Vault, body)
}

fn choose_backup(u: Ui) {
    if u.touch()
        && let Some(path) = rfd::FileDialog::new()
            .set_title("选择加密备份")
            .add_filter(
                "TwinKey、2FAGuard、Stratum 和 2FAS Auth 备份",
                &["twinkey", "2fabackup", "stratum", "authpro", "2fas"],
            )
            .pick_file()
    {
        u.go(Page::Restore(path));
    }
}

fn import_uri_list(u: Ui) {
    if !u.touch() {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title("导入 TOTP 账户文本")
        .add_filter("TOTP 账户文本", &["txt"])
        .pick_file()
    else {
        return;
    };
    if !u.touch() {
        return;
    }
    match u.session.with(|s| s.import_uri_list(&path)) {
        Ok(0) => u.toaster.show("文件中的账户都已存在。"),
        Ok(n) => {
            u.changed();
            u.go(Page::Home);
            u.toaster.show(format!("已导入 {n} 个新账户"));
            u.upload_pending();
        }
        Err(e) => u.toaster.show(e),
    }
}

fn setting_row(
    title: &'static str,
    detail: &'static str,
    glyph: &'static str,
    action: impl Fn() + 'static,
) -> View {
    clickable(
        row()
            .gap(px(12.))
            .px(px(14.))
            .py(px(14.))
            .rounded(px(9.))
            .bg(rgb(WHITE))
            .hover(|s| s.bg(rgb(TINT)))
            .child(icon(glyph, 22., ACCENT))
            .child(
                view()
                    .flex_1()
                    .gap(px(4.))
                    .child(label(title, 15., INK, FontWeight::NORMAL))
                    .child(note(detail)),
            )
            .child(icon("next", 15., MUTED)),
        title,
        action,
    )
}

#[cfg(windows)]
fn update_progress(progress: Signal<updates::Progress>) -> View {
    use updates::Progress;
    const MIB: f64 = 1024. * 1024.;
    view()
        .gap(px(6.))
        .child(dynamic(move || {
            let line = row();
            match progress.get() {
                Progress::Connecting => line.child(note("正在连接下载服务器…")),
                Progress::Downloading { received, total } => line
                    .child(note(format!("正在下载 {}%", received * 100 / total)))
                    .child(view().flex_1())
                    .child(note(format!(
                        "{:.2} / {:.2} MiB",
                        received as f64 / MIB,
                        total as f64 / MIB
                    ))),
                Progress::Verifying => line.child(note("正在校验更新包…")),
                Progress::Installing => line.child(note("正在安装更新…")),
            }
        }))
        .child(
            nsh_base::progress()
                .accessibility_label("更新包下载进度")
                .value(move || match progress.get() {
                    Progress::Connecting => 0.,
                    Progress::Downloading { received, total } => {
                        received as f32 / total as f32 * 100.
                    }
                    Progress::Verifying | Progress::Installing => 100.,
                })
                .track_style(|s| s.h(px(5.)).rounded_full().overflow_hidden().bg(rgb(LINE)))
                .indicator_style(|s| s.h_full().rounded_full().bg(rgb(ACCENT))),
        )
}

#[cfg(windows)]
fn update_card(u: Ui) -> View {
    let card = view()
        .p(px(14.))
        .gap(px(9.))
        .rounded(px(9.))
        .bg(rgb(WHITE))
        .child(label(
            concat!("TwinKey ", env!("CARGO_PKG_VERSION")),
            15.,
            INK,
            FontWeight::SEMIBOLD,
        ));
    let check = move || {
        if u.touch() && u.page.get_untracked() == Page::Vault {
            u.check_update(true);
        }
    };
    match u.update.get() {
        UpdateStatus::Unchecked | UpdateStatus::Current => card.child(secondary("检查更新", check)),
        UpdateStatus::Checking => card.child(note("正在检查更新…")),
        UpdateStatus::Available(update) => {
            let mut card = card.child(note(format!("可更新至 {}", update.version)));
            if let Some(notes) = update.notes.filter(|s| !s.trim().is_empty()) {
                card = card.child(note(notes));
            }
            card.child(primary("下载并安装", move || u.install_update()))
        }
        UpdateStatus::Updating => card.child(update_progress(u.update_progress)),
        UpdateStatus::Installed(version) => card
            .child(note(format!("已安装 {version}，下次启动生效。")))
            .child(secondary("立即重启", move || {
                if u.touch() && u.page.get_untracked() == Page::Vault {
                    u.lock();
                    nsh_core::element::desktop::restart();
                }
            })),
        UpdateStatus::Failed => card.child(secondary("重新检查", check)),
    }
}

fn vault_page(u: Ui) -> AnyElement {
    let body = view()
        .p(px(20.))
        .gap(px(12.))
        .child(label("备份与恢复", 19., INK, FontWeight::SEMIBOLD))
        .child(setting_row(
            "WebDAV 自动备份",
            "新增账户或更换图标时自动备份，可从远端恢复。",
            "restore",
            move || u.go(Page::WebDav),
        ))
        .child(setting_row(
            "导出加密备份",
            "使用独立备份密码，可在其他设备恢复。",
            "file",
            move || u.go(Page::Export),
        ))
        .child(setting_row(
            "恢复加密备份",
            "从 TwinKey、2FAGuard、Stratum 或 2FAS Auth 合并账户。",
            "restore",
            move || choose_backup(u),
        ))
        .child(setting_row(
            "导入账户文本",
            "选择每行一条 TOTP 链接的 .txt 文件。",
            "file",
            move || import_uri_list(u),
        ));
    #[cfg(windows)]
    let body = body
        .child(label("软件更新", 19., INK, FontWeight::SEMIBOLD))
        .child(dynamic(move || update_card(u)));
    view()
        .flex_1()
        .child(
            row()
                .bg(rgb(HEADER))
                .px(px(20.))
                .pt(px(9.))
                .pb(px(16.))
                .child(label("账户库", 27., ACCENT_DARK, FontWeight::BOLD)),
        )
        .child(scroll().flex_1().child(body))
        .into_element()
}
fn restore_page(u: Ui, path: PathBuf) -> AnyElement {
    let password = signal(String::new());
    let file = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let body = view()
        .child(label(file, 18., INK, FontWeight::SEMIBOLD))
        .child(note(
            "输入导出时的密码，无密码的 2FAS 备份可留空。合并时会跳过重复账户。",
        ))
        .child(field(u, "备份密码", "", password, true))
        .child(primary("合并到账户库", move || {
            if !u.touch() {
                return;
            }
            let result = password.with_untracked(|p| u.session.with(|s| s.restore(&path, p)));
            match result {
                Ok(n) => {
                    password.set(String::new());
                    u.changed();
                    u.go(Page::Home);
                    u.toaster.show(format!("已恢复 {n} 个账户"));
                    if n > 0 {
                        u.upload_pending();
                    }
                }
                Err(e) => u.toaster.show(e),
            }
        }));
    sheet(u, "恢复加密备份", Page::Vault, body)
}

fn choice(u: Ui, title: &'static str, index: usize, selected: Signal<usize>) -> View {
    clickable(
        center()
            .flex_1()
            .h(px(33.))
            .rounded(px(6.))
            .bg(move || rgb(if selected.get() == index { TINT } else { WHITE }))
            .child(label(title, 13., ACCENT, FontWeight::NORMAL)),
        title,
        move || {
            if u.touch() {
                selected.set(index)
            }
        },
    )
}
fn add_account(u: Ui, account: Account) {
    if !u.touch() {
        return;
    }
    let result = u.session.with(|s| {
        if !matches!(s.mode, Mode::Open(_)) {
            return Err("请先创建个人账户库。".into());
        }
        s.mutate(|list| {
            if list.iter().any(|a| a.same_token(&account)) {
                return Err("此验证码已在账户库中。".into());
            }
            list.push(account);
            Ok(())
        })
    });
    if result.is_ok() {
        u.search.set(String::new());
        u.upload_pending();
    }
    u.commit(result, Page::Home);
}
fn editor(u: Ui, id: Option<u64>) -> AnyElement {
    if let Some(id) = id {
        return edit_existing(u, id);
    }
    let tab = signal(0usize);
    let issuer = signal(String::new());
    let name = signal(String::new());
    let secret = signal(String::new());
    let uri = signal(String::new());
    let hash = signal(0usize);
    let digits = signal(0usize);
    let period = signal("30".to_string());
    let advanced = signal(false);
    let preview: Signal<Option<Account>> = signal(None);
    let manual = move || {
        view()
            .gap(px(14.))
            .child(field(u, "服务名称", "例如 GitHub", issuer, false))
            .child(field(u, "账户名", "邮箱或用户名", name, false))
            .child(field(u, "设置密钥", "网站提供的 Base32 密钥", secret, true))
            .child(secondary("高级参数", move || {
                if u.touch() {
                    advanced.update(|v| *v = !*v)
                }
            }))
            .child(when(
                move || advanced.get(),
                move || {
                    view()
                        .gap(px(7.))
                        .child(note("散列算法"))
                        .child(
                            row()
                                .gap(px(4.))
                                .child(choice(u, "SHA1", 0, hash))
                                .child(choice(u, "SHA256", 1, hash))
                                .child(choice(u, "SHA512", 2, hash)),
                        )
                        .child(note("验证码位数"))
                        .child(
                            row()
                                .gap(px(4.))
                                .child(choice(u, "6 位", 0, digits))
                                .child(choice(u, "8 位", 1, digits)),
                        )
                        .child(field(u, "有效期（秒）", "30", period, false))
                },
            ))
            .child(primary("保存账户", move || {
                let result = period
                    .get_untracked()
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| "有效期请输入 1–300 的整数。".to_owned())
                    .and_then(|p| {
                        secret.with_untracked(|s| {
                            Account::manual(
                                &issuer.get_untracked(),
                                &name.get_untracked(),
                                s,
                                [Hash::SHA1, Hash::SHA256, Hash::SHA512][hash.get_untracked()],
                                if digits.get_untracked() == 0 { 6 } else { 8 },
                                p,
                            )
                        })
                    });
                match result {
                    Ok(a) => add_account(u, a),
                    Err(e) => u.toaster.show(e),
                }
            }))
    };
    let import = move || {
        let busy = signal(false);
        let read_image = move |source: qr::Source| {
            if busy.get_untracked()
                || u.page.get_untracked() != Page::Add
                || tab.get_untracked() != 1
                || !u.touch()
            {
                return;
            }
            preview.set(None);
            u.toaster.clear();
            busy.set(true);
            spawn(async move {
                let result = blocking(move || source.read())
                    .await
                    .unwrap_or_else(|_| Err("无法识别图片，请重试。".into()));
                busy.set(false);
                if u.page.get_untracked() != Page::Add || tab.get_untracked() != 1 || !u.touch() {
                    return;
                }
                match result {
                    Ok(account) => {
                        uri.set(String::new());
                        preview.set(Some(account));
                    }
                    Err(error) => u.toaster.show(error),
                }
            });
        };
        #[cfg(windows)]
        on_key_with(
            "ctrl+v",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                pass_through: true,
                ..Default::default()
            },
            move |_| {
                if qr::clipboard_has_image() {
                    read_image(qr::Source::Clipboard);
                }
            },
        );
        view()
            .gap(px(14.))
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        secondary("从剪贴板读取", move || {
                            read_image(qr::Source::Clipboard)
                        })
                        .flex_1()
                        .disabled(move || busy.get()),
                    )
                    .child(
                        secondary("选择二维码图片", move || {
                            if !u.touch() {
                                return;
                            }
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("二维码图片", &["png", "jpg", "jpeg"])
                                .pick_file()
                                && u.page.get_untracked() == Page::Add
                            {
                                read_image(qr::Source::File(path));
                            }
                        })
                        .flex_1()
                        .disabled(move || busy.get()),
                    ),
            )
            .child(when(move || busy.get(), || note("正在识别二维码…")))
            .child(field(u, "账户链接", "otpauth://totp/…", uri, true))
            .child(
                secondary("读取链接", move || {
                    if !u.touch() {
                        return;
                    }
                    match uri.with_untracked(|s| Account::from_uri(s)) {
                        Ok(a) => {
                            uri.set(String::new());
                            preview.set(Some(a));
                        }
                        Err(e) => {
                            preview.set(None);
                            u.toaster.show(e);
                        }
                    }
                })
                .disabled(move || busy.get()),
            )
            .child(dynamic(move || {
                preview.with(|item| {
                    item.as_ref()
                        .map(|a| {
                            view()
                                .p(px(14.))
                                .gap(px(8.))
                                .bg(rgb(WHITE))
                                .rounded(px(9.))
                                .child(label(a.issuer.clone(), 18., INK, FontWeight::SEMIBOLD))
                                .child(note(format!(
                                    "{}  ·  {} 位 / {} 秒",
                                    a.name, a.digits, a.period
                                )))
                                .child(primary("添加此账户", move || {
                                    if let Some(a) = preview.get_untracked() {
                                        add_account(u, a)
                                    }
                                }))
                        })
                        .into_iter()
                        .collect::<Vec<_>>()
                })
            }))
    };
    let body = view()
        .child(
            row()
                .gap(px(5.))
                .child(choice(u, "手动输入", 0, tab))
                .child(choice(u, "二维码 / 链接", 1, tab)),
        )
        .child(when(move || tab.get() == 0, manual).otherwise(import));
    sheet(u, "添加账户", Page::Home, body)
}
fn edit_existing(u: Ui, id: u64) -> AnyElement {
    let Some((service, username, favorite, copies, params, custom)) = u.session.with(|s| {
        s.accounts.iter().find(|a| a.id == id).map(|a| {
            (
                a.issuer.clone(),
                a.name.clone(),
                a.favorite,
                a.copies,
                format!("{:?}  ·  {} 位  ·  {} 秒", a.hash, a.digits, a.period),
                a.icon.custom.clone(),
            )
        })
    }) else {
        return home(u);
    };
    let issuer = signal(service);
    let name = signal(username);
    let fav = signal(favorite);
    let custom = signal(custom);
    let loading = signal(false);
    let editor = Owner::current();
    let select_icon = move || {
        if !u.touch() || loading.get_untracked() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("选择账户图标")
            .add_filter("图标图片", &["svg", "png", "jpg", "jpeg", "bmp"])
            .pick_file()
        else {
            return;
        };
        if !u.touch() || u.page.get_untracked() != Page::Edit(id) {
            return;
        }
        loading.set(true);
        editor.run(|| {
            spawn(async move {
                let result = blocking(move || CustomIcon::from_file(&path)).await;
                loading.set(false);
                if !u.touch() || u.page.get_untracked() != Page::Edit(id) {
                    return;
                }
                match result {
                    Ok(Ok(icon)) => custom.set(Some(icon)),
                    Ok(Err(e)) => u.toaster.show(e),
                    Err(_) => u.toaster.show("图标读取中断，请重试。"),
                }
            })
        });
    };
    let body = view()
        .child(note(format!("已复制 {copies} 次   /   {params}")))
        .child(
            row()
                .gap(px(10.))
                .child(dynamic(move || {
                    account_logo(u, &issuer.get(), custom.get().as_ref())
                }))
                .child(
                    when(move || loading.get(), || note("正在读取图标…"))
                        .otherwise(move || secondary("更换图标", select_icon)),
                )
                .child(when(
                    move || custom.with(|icon| icon.is_some()) && !loading.get(),
                    move || {
                        secondary("恢复默认图标", move || {
                            if u.touch() {
                                custom.set(None);
                            }
                        })
                    },
                )),
        )
        .child(field(u, "服务名称", "服务名称", issuer, false))
        .child(field(u, "账户名", "邮箱或用户名", name, false))
        .child(clickable(
            row()
                .h(px(36.))
                .gap(px(9.))
                .child(icon("star", 17., ACCENT))
                .child(
                    text(move || {
                        if fav.get() {
                            "已收藏"
                        } else {
                            "加入收藏"
                        }
                    })
                    .text_size(px(14.))
                    .text_color(rgb(ACCENT)),
                ),
            "切换收藏",
            move || {
                if u.touch() {
                    fav.update(|v| *v = !*v)
                }
            },
        ))
        .child(primary("保存更改", move || {
            if loading.get_untracked() || !u.touch() {
                return;
            }
            let result = u.session.with(|s| {
                s.mutate(|list| {
                    let a = list.iter_mut().find(|a| a.id == id).ok_or("找不到账户。")?;
                    a.issuer = issuer.get_untracked().trim().into();
                    a.name = name.get_untracked().trim().into();
                    a.favorite = fav.get_untracked();
                    a.icon.set(custom.get_untracked());
                    a.validate()
                })
            });
            let saved = result.is_ok();
            u.commit(result, Page::Home);
            if saved {
                u.upload_pending();
            }
        }))
        .child(secondary("删除账户", move || {
            u.go(Page::Delete {
                id,
                from_editor: true,
            })
        }));
    sheet(u, "管理账户", Page::Home, body)
}
fn confirm_delete(u: Ui, id: u64, from_editor: bool) -> AnyElement {
    let back = if from_editor {
        Page::Edit(id)
    } else {
        Page::Home
    };
    let cancel = back.clone();
    let name = u.session.with(|s| {
        s.accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| format!("{} · {}", a.issuer, a.name))
            .unwrap_or_default()
    });
    let body = view()
        .child(label(name, 20., INK, FontWeight::BOLD))
        .child(note(
            "删除后将停止生成验证码，请确认已保存备份或网站恢复码。",
        ))
        .child(secondary("保留账户", move || u.go(cancel.clone())))
        .child(primary("确认删除", move || {
            if !u.touch() {
                return;
            }
            let result = u.session.with(|s| {
                s.mutate(|list| {
                    list.retain(|a| a.id != id);
                    Ok(())
                })
            });
            u.commit(result, Page::Home);
        }));
    sheet(u, "删除账户", back, body)
}
