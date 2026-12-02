use crate::{
    account::{Account, Hash, Result},
    design::*,
    logos::{self, Logos},
    qr,
    session::{self, Mode, Session},
    system_auth::{self, Binding},
    updates,
    vault::{self, LocalFile},
};
use nsh_core::element::{
    ContextMenuEvent,
    desktop::{MenuItem, popup_menu_at},
    input,
};
use nsh_core::prelude::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
mod dav;

#[derive(Clone, PartialEq)]
enum Page {
    Home,
    Vault,
    VaultPassword,
    Export,
    WebDav,
    Unlock,
    Add,
    Edit(u64),
    Delete { id: u64, from_editor: bool },
    Restore(PathBuf),
}

#[derive(Clone, PartialEq)]
enum UpdateStatus {
    Unchecked,
    Checking,
    Current,
    Available(Box<nsh_updater::Available>),
    Installing,
    Installed(String),
    Failed(String),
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
    notice: Signal<String>,
    expires: Stored<Option<Instant>>,
    verification: Stored<Option<Receiver<Result<(LocalFile, Binding)>>>>,
    verifying: Signal<bool>,
    auth_message: Signal<String>,
    update: Signal<UpdateStatus>,
    dav_task: Signal<dav::Task>,
    dav_message: Signal<String>,
    dav_cancelled: Stored<Arc<AtomicBool>>,
}

impl Ui {
    fn begin_unlock(self) {
        if self.verifying.get_untracked() || !self.session.with(|s| matches!(s.mode, Mode::Locked))
        {
            return;
        }
        let path = self.session.with(|s| s.location.file.clone());
        let (tx, rx) = mpsc::channel();
        self.auth_message.set(String::new());
        let worker = std::thread::Builder::new()
            .name("windows-auth".into())
            .spawn(move || {
                let result = vault::inspect(&path).and_then(|source| {
                    system_auth::authenticate(source).map(|binding| (source, binding))
                });
                let _ = tx.send(result);
            });
        if worker.is_err() {
            self.auth_message
                .set("无法启动 Windows 身份验证，请重试。".into());
            return;
        }
        self.verification.replace(Some(rx));
        self.verifying.set(true);
    }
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
        if self.page.get_untracked() != Page::Unlock {
            return;
        }
        match result
            .and_then(|(source, binding)| self.session.with(|s| s.finish_unlock(source, binding)))
        {
            Ok(()) => {
                if self.session.with(|s| matches!(s.mode, Mode::Open(_))) {
                    self.go(Page::Home);
                    self.upload_pending();
                } else {
                    self.go(Page::VaultPassword);
                }
            }
            Err(error) => self.auth_message.set(error),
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
        self.dav_message.set(String::new());
        self.session.with(|s| s.lock());
        self.search.set(String::new());
        self.notice.set(String::new());
        self.auth_message.set(String::new());
        self.page.set(Page::Unlock);
    }
    fn go(self, page: Page) {
        if self.touch()
            && self.session.with(|s| match page {
                Page::Unlock => matches!(s.mode, Mode::Locked),
                Page::VaultPassword => matches!(s.mode, Mode::Password(_)),
                _ => matches!(s.mode, Mode::Open(_)),
            })
        {
            self.notice.set(String::new());
            let check_on_open = page == Page::Home
                && self
                    .update
                    .with_untracked(|s| matches!(s, UpdateStatus::Unchecked));
            self.page.set(page);
            if check_on_open {
                self.check_update();
            }
        }
    }
    fn check_update(self) {
        if !self.update.with_untracked(|s| {
            matches!(
                s,
                UpdateStatus::Unchecked | UpdateStatus::Current | UpdateStatus::Failed(_)
            )
        }) {
            return;
        }
        self.update.set(UpdateStatus::Checking);
        // The job belongs to the window so navigating away or locking cannot orphan its status.
        self.owner.run(|| {
            spawn(async move {
                let status = match blocking(updates::check).await {
                    Ok(Ok(Some(update))) => UpdateStatus::Available(Box::new(update)),
                    Ok(Ok(None)) => UpdateStatus::Current,
                    Ok(Err(error)) => UpdateStatus::Failed(error),
                    Err(_) => UpdateStatus::Failed("更新检查中断，请重试。".into()),
                };
                self.update.set(status);
            });
        });
    }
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
        self.update.set(UpdateStatus::Installing);
        self.owner.run(|| {
            spawn(async move {
                let status = match blocking(move || updates::install(&update)).await {
                    Ok(Ok(())) => UpdateStatus::Installed(version),
                    Ok(Err(error)) => UpdateStatus::Failed(error),
                    Err(_) => UpdateStatus::Failed("安装更新中断，请重新检查。".into()),
                };
                self.update.set(status);
            });
        });
    }
    fn info(self, message: impl Into<String>) {
        self.notice.set(message.into());
        self.expires
            .replace(Some(Instant::now() + Duration::from_secs(8)));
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
            Err(e) => self.info(e),
        }
    }
}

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
                .child(icon("brand", 18., ACCENT))
                .child(label("TwinKey", 14., ACCENT_DARK, FontWeight::SEMIBOLD)),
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
    crate::update_install::cleanup();
    let logos = Logos::new(session.location.file.with_file_name("icons"));
    let u = Ui {
        owner: Owner::current(),
        session: stored(session),
        logos: stored(logos),
        logo_revision: signal(0),
        page: signal(Page::Unlock),
        revision: signal(0),
        time: signal(session::now()),
        search: signal(String::new()),
        notice: signal(String::new()),
        expires: stored(None),
        verification: stored(None),
        verifying: signal(false),
        auth_message: signal(String::new()),
        update: signal(UpdateStatus::Unchecked),
        dav_task: signal(dav::Task::Idle),
        dav_message: signal(String::new()),
        dav_cancelled: stored(Arc::default()),
    };
    set_timeout(Duration::from_millis(120), move || u.begin_unlock());
    // Visible tiles retry after the network returns, even if the list has not changed.
    set_interval(Duration::from_secs(90), move || {
        u.logo_revision.update(|n| *n += 1)
    });
    set_interval(Duration::from_millis(250), move || {
        if u.logos.with(Logos::poll) {
            u.logo_revision.update(|n| *n += 1);
        }
        u.poll_unlock();
        u.time.set(session::now());
        u.session.with(|s| s.clear_clipboard(false));
        if u.session.with(|s| s.idle()) {
            u.lock();
        }
        if u.expires.with(|v| v.is_some_and(|t| t <= Instant::now())) {
            u.expires.replace(None);
            u.notice.set(String::new());
        }
    });
    on_key("ctrl+l", move |_| {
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
                Page::Unlock => auth(u),
                Page::Add => editor(u, None),
                Page::Edit(id) => editor(u, Some(id)),
                Page::Delete { id, from_editor } => confirm_delete(u, id, from_editor),
                Page::Restore(path) => restore_page(u, path),
            })
        }))
        .child(when(
            move || {
                u.page.get() == Page::Home
                    && u.update.with(|s| matches!(s, UpdateStatus::Available(_)))
            },
            move || {
                clickable(
                    row()
                        .justify_between()
                        .px(px(19.))
                        .py(px(9.))
                        .bg(rgb(TINT))
                        .hover(|s| s.bg(rgb(PRESSED)))
                        .child(label("TwinKey 有新版本", 13., INK, FontWeight::MEDIUM))
                        .child(label("查看更新", 13., ACCENT, FontWeight::SEMIBOLD)),
                    "查看 TwinKey 更新",
                    move || u.go(Page::Vault),
                )
            },
        ))
        .child(when(
            move || !u.notice.get().is_empty(),
            move || {
                row().bg(rgb(TINT)).px(px(19.)).py(px(9.)).child(
                    text(move || u.notice.get())
                        .text_size(px(13.))
                        .text_color(rgb(ACCENT_DARK)),
                )
            },
        ))
        .child(when(
            move || matches!(u.page.get(), Page::Home | Page::Vault),
            move || footer(u),
        ))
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
            .child(label("添加账户", 13., WHITE, FontWeight::SEMIBOLD)),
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
        .child(scroll().flex_1().child(dynamic(move || {
            u.revision.get();
            let query = u.search.get().trim().to_lowercase();
            let rows = u.session.with(|s| {
                s.accounts
                    .iter()
                    .filter(|a| a.issuer.to_lowercase().contains(&query))
                    .map(|a| account_row(u, a))
                    .collect::<Vec<_>>()
            });
            if rows.is_empty() {
                center()
                    .py(px(47.))
                    .child(label("没有匹配的服务", 16., MUTED, FontWeight::MEDIUM))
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

fn account_row(u: Ui, a: &Account) -> View {
    let key = logos::brand_key(&a.issuer);
    let initial = a.issuer.chars().next().unwrap_or('T').to_string();
    let logo = tile(dynamic(move || {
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
    }));
    let id = a.id;
    let period = u64::from(a.period);
    let digits = a.digits;
    let details = view()
        .flex_1()
        .min_w(px(0.))
        .gap(px(2.))
        .child(label(a.issuer.clone(), 15., INK, FontWeight::SEMIBOLD).number_of_lines(1))
        .child(label(a.name.clone(), 12., MUTED, FontWeight::NORMAL).number_of_lines(1));
    let account = a.clone();
    let step = computed(move || u.time.get() / period);
    let number = text(move || {
        let code = account.code(step.get() * period);
        let n = code.len() / 2;
        format!("{} {}", &code[..n], &code[n..])
    })
    .font_family("Consolas")
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(rgb(INK))
    .text_size(px(if digits == 8 { 20. } else { 23. }))
    .number_of_lines(1);
    let countdown =
        row()
            .gap(px(5.))
            .child(
                view()
                    .w(px(26.))
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(rgb(LINE))
                    .child(
                        view()
                            .h(px(3.))
                            .rounded(px(2.))
                            .w(move || {
                                px(26. * (period - u.time.get() % period) as f32 / period as f32)
                            })
                            .bg(rgb(ACCENT)),
                    ),
            )
            .child(
                text(move || format!("{:02} 秒", period - u.time.get() % period))
                    .text_color(rgb(MUTED))
                    .text_size(px(11.)),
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
            .child(view().items_end().child(number).child(countdown)),
        format!("复制 {} 验证码", a.issuer),
        move || {
            if !u.touch() {
                return;
            }
            match u.session.with(|s| s.copy(id)) {
                Ok(()) => {
                    u.changed();
                    u.info("已复制验证码");
                }
                Err(e) => u.info(e),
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
    view()
        .gap(px(6.))
        .child(label(title, 13., INK, FontWeight::SEMIBOLD))
        .child(
            input()
                .h(px(41.))
                .px(px(11.))
                .bg(rgb(WHITE))
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(FIELD_BORDER))
                .focus(|s| s.border_color(rgb(ACCENT)))
                .text_size(px(14.))
                .text_color(rgb(INK))
                .placeholder_color(rgb(MUTED))
                .caret_color(rgb(ACCENT))
                .selection_color(rgb(PRESSED))
                .placeholder(hint)
                .label(title)
                .masked(masked)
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

fn auth(u: Ui) -> AnyElement {
    center()
        .flex_1()
        .px(px(28.))
        .gap(px(18.))
        .child(when(
            move || !u.auth_message.get().is_empty(),
            move || {
                text(move || u.auth_message.get())
                    .text_color(rgb(MUTED))
                    .text_size(px(14.))
            },
        ))
        .child(
            when(move || u.verifying.get(), || note("正在验证 Windows 身份…")).otherwise(
                move || primary("使用 Windows 验证解锁", move || u.begin_unlock()),
            ),
        )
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
        (
            "解锁账户库",
            "Windows 身份已验证，请输入账户库密码。",
            "解锁",
        )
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
            Err(e) => u.info(e),
        }
    };
    on_key("enter", move |_| submit());
    let mut form = view()
        .px(px(28.))
        .pt(px(54.))
        .gap(px(18.))
        .child(label(title, 26., INK, FontWeight::BOLD))
        .child(note(help))
        .child(field(
            u,
            "账户库密码",
            if setup { "至少 15 个字符" } else { "" },
            password,
            true,
        ));
    if setup {
        form = form.child(field(u, "确认账户库密码", "", confirm, true));
    }
    scroll()
        .flex_1()
        .child(
            form.child(primary(action, submit))
                .child(secondary("取消", move || u.lock())),
        )
        .into_element()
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
                u.info(error);
                return;
            }
            if !password.with_untracked(|p| confirm.with_untracked(|c| p == c)) {
                u.info("两次输入的备份密码不一致。");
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
                    u.info("加密备份已保存");
                }
                Err(error) => u.info(error),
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
        Ok(0) => u.info("文件中的账户都已存在。"),
        Ok(n) => {
            u.changed();
            u.go(Page::Home);
            u.info(format!("已导入 {n} 个新账户"));
            u.upload_pending();
        }
        Err(e) => u.info(e),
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
                    .child(label(title, 15., INK, FontWeight::SEMIBOLD))
                    .child(note(detail)),
            )
            .child(icon("next", 15., MUTED)),
        title,
        action,
    )
}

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
            u.check_update();
        }
    };
    match u.update.get() {
        UpdateStatus::Unchecked => card.child(secondary("检查更新", check)),
        UpdateStatus::Checking => card.child(note("正在检查更新…")),
        UpdateStatus::Current => card
            .child(note("已是最新版本。"))
            .child(secondary("检查更新", check)),
        UpdateStatus::Available(update) => {
            let mut card = card.child(note(format!("可更新至 {}", update.version)));
            if let Some(notes) = update.notes.filter(|s| !s.trim().is_empty()) {
                card = card.child(note(notes));
            }
            card.child(primary("下载并安装", move || u.install_update()))
        }
        UpdateStatus::Installing => card.child(note("正在下载、校验并安装更新…")),
        UpdateStatus::Installed(version) => card
            .child(note(format!("已安装 {version}，下次启动生效。")))
            .child(secondary("立即重启", move || {
                if u.touch() && u.page.get_untracked() == Page::Vault {
                    u.lock();
                    nsh_core::element::desktop::restart();
                }
            })),
        UpdateStatus::Failed(error) => card.child(note(error)).child(secondary("重新检查", check)),
    }
}

fn vault_page(u: Ui) -> AnyElement {
    let body = view()
        .p(px(20.))
        .gap(px(12.))
        .child(label("备份与恢复", 19., INK, FontWeight::SEMIBOLD))
        .child(setting_row(
            "WebDAV 自动备份",
            "新增账户时备份，也可从远端恢复。",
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
        ))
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
                    u.info(format!("已恢复 {n} 个账户"));
                    if n > 0 {
                        u.upload_pending();
                    }
                }
                Err(e) => u.info(e),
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
            .child(label(title, 13., ACCENT, FontWeight::SEMIBOLD)),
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
                    Err(e) => u.info(e),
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
            u.notice.set(String::new());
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
                    Err(error) => u.info(error),
                }
            });
        };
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
                            u.info(e);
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
    let Some((service, username, favorite, copies, params)) = u.session.with(|s| {
        s.accounts.iter().find(|a| a.id == id).map(|a| {
            (
                a.issuer.clone(),
                a.name.clone(),
                a.favorite,
                a.copies,
                format!("{:?}  ·  {} 位  ·  {} 秒", a.hash, a.digits, a.period),
            )
        })
    }) else {
        return home(u);
    };
    let issuer = signal(service);
    let name = signal(username);
    let fav = signal(favorite);
    let body = view()
        .child(note(format!("已复制 {copies} 次   /   {params}")))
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
            if !u.touch() {
                return;
            }
            let result = u.session.with(|s| {
                s.mutate(|list| {
                    let a = list.iter_mut().find(|a| a.id == id).ok_or("找不到账户。")?;
                    a.issuer = issuer.get_untracked().trim().into();
                    a.name = name.get_untracked().trim().into();
                    a.favorite = fav.get_untracked();
                    a.validate()
                })
            });
            u.commit(result, Page::Home);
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
