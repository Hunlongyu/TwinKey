use crate::{platform, store::Vault};
use nsh_core::{platform::Lifecycle, prelude::*};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use twinkey_core::{
    account::{Account, Hash, Result},
    qr, vault,
};
use zeroize::Zeroizing;

const INK: u32 = 0x202937;
const MUTED: u32 = 0x525f70;
const BLUE: u32 = 0x294f9a;
const PAPER: u32 = 0xf5f6f8;
const TINT: u32 = 0xe7edf9;
const LINE: u32 = 0xd7dee8;
const WHITE: u32 = 0xffffff;
const IDLE: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Locked,
    Home,
    Tools,
    Add,
    Edit(u64),
    Delete(u64),
    Export,
    Import,
}
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Backup,
    Qr,
}
#[derive(Clone, Copy)]
struct Ui {
    owner: Owner,
    path: Stored<PathBuf>,
    vault: Stored<Option<Vault>>,
    page: Signal<Page>,
    rev: Signal<u64>,
    time: Signal<u64>,
    message: Signal<String>,
    search: Signal<String>,
    active: Stored<Instant>,
    generation: Stored<u64>,
    busy: Signal<bool>,
    document: Stored<Option<(Pick, String)>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn label(s: impl Into<String>, size: f32, color: u32, weight: FontWeight) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(rgb(color))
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
        .bg(rgb(if primary { BLUE } else { TINT }))
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(name.clone())
        .on_press(action)
        .child(label(
            name,
            15.,
            if primary { WHITE } else { BLUE },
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
    view()
        .gap(px(6.))
        .child(label(title, 14., INK, FontWeight::MEDIUM))
        .child(
            nsh_core::element::input()
                .h(px(52.))
                .px(px(12.))
                .bg(rgb(WHITE))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(LINE))
                .focus(|s| s.border_color(rgb(BLUE)))
                .text_size(px(16.))
                .text_color(rgb(INK))
                .placeholder_color(rgb(MUTED))
                .caret_color(rgb(BLUE))
                .auto_correct(false)
                .masked(masked)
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
    fn say(self, s: impl Into<String>) {
        self.message.set(s.into());
    }
    fn changed(self) {
        self.rev.update(|v| *v += 1);
    }
    fn go(self, page: Page) {
        if page != Page::Locked && self.vault.with(|v| v.is_none()) {
            return;
        }
        self.touch();
        self.say("");
        dismiss_keyboard();
        self.page.set(page);
    }
    fn lock(self) {
        self.generation.with(|n| *n += 1);
        self.vault.replace(None);
        self.busy.set(false);
        self.search.set(String::new());
        self.message.set(String::new());
        self.page.set(Page::Locked);
        self.changed();
    }
    fn edit<T>(self, f: impl FnOnce(&mut Vault) -> Result<T>) -> Result<T> {
        if self.active.with(|v| v.elapsed() >= IDLE) {
            self.lock();
        }
        self.touch();
        self.vault
            .with(|s| f(s.as_mut().ok_or("请先解锁账户库。")?))
    }
    fn saved(self, result: Result<usize>, destination: Page) {
        match result {
            Ok(n) => {
                self.document.replace(None);
                self.changed();
                self.go(destination);
                self.say(if n == 0 {
                    "账户已存在".into()
                } else {
                    format!("已添加 {n} 个账户")
                });
            }
            Err(e) => self.say(e),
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
                    Ok(Some(uri)) => {
                        self.document.replace(Some((kind, uri)));
                        self.go(Page::Import);
                    }
                    Ok(None) => (),
                    Err(e) => self.say(e),
                }
            })
        });
    }
    fn back(self) -> bool {
        match self.page.get_untracked() {
            Page::Locked => return false,
            Page::Home => {
                self.lock();
                return false;
            }
            Page::Delete(id) => self.go(Page::Edit(id)),
            Page::Export => self.go(Page::Tools),
            Page::Import => {
                self.document.replace(None);
                self.go(Page::Tools);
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
        owner: Owner::current(),
        path: stored(path),
        vault: stored(None),
        page: signal(Page::Locked),
        rev: signal(0),
        time: signal(now()),
        message: signal(String::new()),
        search: signal(String::new()),
        active: stored(Instant::now()),
        generation: stored(0),
        busy: signal(false),
        document: stored(None),
    };
    effect(move || {
        if lifecycle() == Lifecycle::Background {
            untracked(|| u.lock());
        }
    });
    on_back_press(move || u.back());
    set_interval(Duration::from_secs(1), move || {
        u.time.set(now());
        if u.vault.with(|v| v.is_some()) && u.active.with(|v| v.elapsed() >= IDLE) {
            u.lock();
        }
    });
    view()
        .flex_1()
        .bg(rgb(PAPER))
        .pt(move || safe_area().top)
        .pb(move || px(safe_area().bottom.0.max(keyboard_height().0)))
        .pl(move || safe_area().left)
        .pr(move || safe_area().right)
        .child(
            row()
                .min_h(px(56.))
                .px(px(20.))
                .justify_between()
                .bg(rgb(WHITE))
                .child(label("TwinKey", 21., BLUE, FontWeight::BOLD))
                .child(dynamic(move || match u.page.get() {
                    Page::Home => button("账户库", false, move || u.go(Page::Tools)).into_element(),
                    Page::Locked => view().into_element(),
                    _ => button("返回", false, move || {
                        u.back();
                    })
                    .into_element(),
                })),
        )
        .child(when(
            move || !u.message.get().is_empty(),
            move || {
                view().px(px(20.)).py(px(9.)).bg(rgb(TINT)).child(
                    text(move || u.message.get())
                        .text_size(px(14.))
                        .text_color(rgb(INK)),
                )
            },
        ))
        .child(dynamic(move || {
            let page = u.page.get();
            u.rev.get();
            untracked(|| match page {
                Page::Locked => unlock(u),
                Page::Home => home(u),
                Page::Tools => tools(u),
                Page::Add => add(u),
                Page::Edit(id) => edit(u, id),
                Page::Delete(id) => delete(u, id),
                Page::Export => export(u),
                Page::Import => import(u),
            })
        }))
        .into_element()
}

fn unlock(u: Ui) -> AnyElement {
    let path = u.path.get();
    let new = match path.try_exists() {
        Ok(exists) => !exists,
        Err(_) => return content(panel().child(note("无法检查账户库。"))),
    };
    let password = secret();
    let confirm = secret();
    let mut form = panel()
        .child(label(
            if new {
                "创建账户库"
            } else {
                "解锁账户库"
            },
            28.,
            INK,
            FontWeight::BOLD,
        ))
        .child(note(if new {
            "账户保存在此设备。请妥善保存密码，换机时用加密备份恢复。"
        } else {
            "请输入此设备的账户库密码。"
        }))
        .child(field(
            u,
            "账户库密码",
            if new { "至少 15 个字符" } else { "" },
            password,
            true,
        ));
    if new {
        form = form.child(field(u, "确认账户库密码", "", confirm, true));
    }
    content(form.child(dynamic(move || {
        if u.busy.get() {
            note("正在解锁…").into_element()
        } else {
            let path = path.clone();
            button(
                if new { "创建并解锁" } else { "解锁" },
                true,
                move || {
                    if u.busy.get_untracked() {
                        return;
                    }
                    let pass = password.get_untracked();
                    if new
                        && (pass.trim().chars().count() < 15
                            || !confirm.with_untracked(|v| v.as_str() == pass.as_str()))
                    {
                        u.say("请两次输入相同的账户库密码，至少 15 个字符。");
                        return;
                    }
                    let path = path.clone();
                    let generation = u.generation.get();
                    u.busy.set(true);
                    u.say("");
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
                                    u.go(if u.document.with(|d| d.is_some()) {
                                        Page::Import
                                    } else {
                                        Page::Home
                                    });
                                }
                                Ok(Err(e)) => u.say(e),
                                Err(_) => u.say("解锁中断，请重试。"),
                            }
                        })
                    });
                },
            )
            .into_element()
        }
    })))
}

fn home(u: Ui) -> AnyElement {
    let body = panel().child(
        row()
            .justify_between()
            .child(label("验证码", 28., INK, FontWeight::BOLD))
            .child(button("添加账户", true, move || u.go(Page::Add))),
    );
    if u.vault
        .with(|v| v.as_ref().is_none_or(|v| v.accounts.is_empty()))
    {
        return content(
            body.child(note("账户库为空。可以添加验证器密钥，也可以恢复已有备份。"))
                .child(button("从备份恢复", false, move || {
                    u.choose(Pick::Backup)
                })),
        );
    }
    content(
        body.child(field(u, "搜索", "服务名称或账户名", u.search, false))
            .child(dynamic(move || {
                let query = u.search.get().trim().to_lowercase();
                let mut list = view().gap(px(8.));
                let entries = u.vault.with(|v| {
                    v.as_ref()
                        .map(|v| {
                            v.accounts
                                .iter()
                                .filter(|a| {
                                    a.issuer.to_lowercase().contains(&query)
                                        || a.name.to_lowercase().contains(&query)
                                })
                                .map(|a| {
                                    (a.id, a.issuer.clone(), a.name.clone(), a.favorite, a.period)
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                });
                if entries.is_empty() {
                    return list.child(note("没有匹配的账户。"));
                }
                for (id, issuer, name, favorite, period) in entries {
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
                        .label(format!("复制 {issuer} 验证码"))
                        .on_press(move || {
                            let result = u.edit(|v| {
                                let a = v
                                    .accounts
                                    .iter()
                                    .find(|a| a.id == id)
                                    .ok_or("找不到账户。")?;
                                let t = now();
                                platform::copy_code(
                                    &a.code(t),
                                    a.period as u32 - (t % u64::from(a.period)) as u32,
                                )?;
                                v.update(|list| {
                                    let a = list
                                        .iter_mut()
                                        .find(|a| a.id == id)
                                        .ok_or("找不到账户。")?;
                                    a.copies = a.copies.saturating_add(1);
                                    Ok(())
                                })
                            });
                            match result {
                                Ok(()) => {
                                    u.changed();
                                    u.say("验证码已复制");
                                }
                                Err(e) => u.say(e),
                            }
                        })
                        .child(label(title, 17., INK, FontWeight::SEMIBOLD))
                        .child(note(name))
                        .child(
                            text(move || {
                                let time = u.time.get();
                                u.vault.with(|v| {
                                    v.as_ref()
                                        .and_then(|v| v.accounts.iter().find(|a| a.id == id))
                                        .map(|a| a.code(time))
                                        .unwrap_or_default()
                                })
                            })
                            .font_family("monospace")
                            .text_size(px(27.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(BLUE)),
                        );
                    list = list.child(
                        row()
                            .px(px(16.))
                            .py(px(10.))
                            .gap(px(8.))
                            .rounded(px(14.))
                            .bg(rgb(WHITE))
                            .child(copy)
                            .child(
                                view()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        text(move || {
                                            format!(
                                                "{} 秒",
                                                u64::from(period)
                                                    - u.time.get() % u64::from(period)
                                            )
                                        })
                                        .text_size(px(12.))
                                        .text_color(rgb(MUTED)),
                                    )
                                    .child(button("管理", false, move || u.go(Page::Edit(id)))),
                            ),
                    );
                }
                list
            })),
    )
}

fn tools(u: Ui) -> AnyElement {
    content(
        panel()
            .child(label("账户库", 28., INK, FontWeight::BOLD))
            .child(button("导出加密备份", true, move || {
                u.go(Page::Export)
            }))
            .child(button("从备份恢复", false, move || {
                u.choose(Pick::Backup)
            }))
            .child(button("立即锁定", false, move || u.lock())),
    )
}

fn add(u: Ui) -> AnyElement {
    let issuer = signal(String::new());
    let name = signal(String::new());
    let seed = secret();
    let advanced = signal(false);
    let algorithm = signal("SHA1".to_string());
    let digits = signal("6".to_string());
    let period = signal("30".to_string());
    let uri = secret();
    let by_link = signal(false);
    content(
        panel()
            .child(label("添加账户", 28., INK, FontWeight::BOLD))
            .child(
                row()
                    .gap(px(8.))
                    .child(button("手动输入", false, move || by_link.set(false)))
                    .child(button("账户链接", false, move || by_link.set(true))),
            )
            .child(dynamic(move || {
                if by_link.get() {
                    view()
                        .gap(px(16.))
                        .child(field(u, "账户链接", "otpauth://totp/…", uri, true))
                } else {
                    view()
                        .gap(px(16.))
                        .child(field(u, "服务名称", "例如 GitHub", issuer, false))
                        .child(field(u, "账户名", "邮箱或用户名", name, false))
                        .child(field(u, "验证器密钥", "Base32 密钥", seed, true))
                        .child(button("高级参数", false, move || {
                            advanced.update(|v| *v = !*v)
                        }))
                        .child(when(
                            move || advanced.get(),
                            move || {
                                view()
                                    .gap(px(12.))
                                    .child(field(
                                        u,
                                        "算法",
                                        "SHA1、SHA256 或 SHA512",
                                        algorithm,
                                        false,
                                    ))
                                    .child(field(u, "验证码位数", "6 或 8", digits, false))
                                    .child(field(u, "有效期（秒）", "1–300", period, false))
                            },
                        ))
                }
            }))
            .child(button("保存账户", true, move || {
                let parsed = if by_link.get_untracked() {
                    uri.with_untracked(|v| Account::from_uri(v))
                } else {
                    (|| {
                        Account::manual(
                            &issuer.get_untracked(),
                            &name.get_untracked(),
                            &seed.get_untracked(),
                            Hash::parse(algorithm.get_untracked().trim())?,
                            digits
                                .get_untracked()
                                .trim()
                                .parse()
                                .map_err(|_| "验证码位数无效。")?,
                            period
                                .get_untracked()
                                .trim()
                                .parse()
                                .map_err(|_| "有效期无效。")?,
                        )
                    })()
                };
                u.saved(
                    parsed.and_then(|a| u.edit(|v| v.merge(vec![a]))),
                    Page::Home,
                );
            }))
            .child(button("从二维码图片添加", false, move || {
                u.choose(Pick::Qr)
            })),
    )
}

fn edit(u: Ui, id: u64) -> AnyElement {
    let Some((issuer, name, fav)) = u.vault.with(|v| {
        v.as_ref()?
            .accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| (a.issuer.clone(), a.name.clone(), a.favorite))
    }) else {
        return content(panel().child(note("找不到账户。")));
    };
    let issuer = signal(issuer);
    let name = signal(name);
    let favorite = signal(fav);
    content(
        panel()
            .child(label("管理账户", 28., INK, FontWeight::BOLD))
            .child(field(u, "服务名称", "", issuer, false))
            .child(field(u, "账户名", "", name, false))
            .child(dynamic(move || {
                button(
                    if favorite.get() {
                        "已收藏 · 取消收藏"
                    } else {
                        "收藏账户"
                    },
                    false,
                    move || favorite.update(|v| *v = !*v),
                )
            }))
            .child(button("保存更改", true, move || {
                let result = u.edit(|v| {
                    v.update(|list| {
                        let a = list.iter_mut().find(|a| a.id == id).ok_or("找不到账户。")?;
                        a.issuer = issuer.get_untracked().trim().into();
                        a.name = name.get_untracked().trim().into();
                        a.favorite = favorite.get_untracked();
                        a.validate()
                    })
                });
                match result {
                    Ok(()) => {
                        u.go(Page::Home);
                        u.say("已保存更改");
                    }
                    Err(e) => u.say(e),
                }
            }))
            .child(button("删除账户", false, move || {
                u.go(Page::Delete(id))
            })),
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
            .child(label("删除账户？", 28., INK, FontWeight::BOLD))
            .child(note(format!(
                "删除后，此设备将无法为 {service} 生成验证码。"
            )))
            .child(button("保留账户", true, move || u.go(Page::Edit(id))))
            .child(button("确认删除", false, move || {
                match u.edit(|v| {
                    v.update(|list| {
                        list.retain(|a| a.id != id);
                        Ok(())
                    })
                }) {
                    Ok(()) => u.go(Page::Home),
                    Err(e) => u.say(e),
                }
            })),
    )
}

fn export(u: Ui) -> AnyElement {
    let password = secret();
    let confirm = secret();
    content(
        panel()
            .child(label("导出加密备份", 28., INK, FontWeight::BOLD))
            .child(note(
                "这份备份可在 TwinKey 的 Android 和 Windows 版恢复。请单独保存备份密码。",
            ))
            .child(field(
                u,
                "备份密码",
                vault::BACKUP_PASSWORD_HINT,
                password,
                true,
            ))
            .child(field(u, "确认备份密码", "", confirm, true))
            .child(button("选择保存位置", true, move || {
                if u.busy.get_untracked() {
                    return;
                }
                let pass = password.get_untracked();
                if let Err(e) = vault::validate_backup_password(&pass) {
                    u.say(e);
                    return;
                }
                if !confirm.with_untracked(|c| c.as_str() == pass.as_str()) {
                    u.say("两次输入的备份密码不一致。");
                    return;
                }
                let rows = match u.edit(|v| Ok(v.accounts.clone())) {
                    Ok(rows) => rows,
                    Err(e) => {
                        u.say(e);
                        return;
                    }
                };
                let generation = u.generation.get();
                u.busy.set(true);
                u.say("正在加密备份…");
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
                                u.say(e);
                                return;
                            }
                            Err(_) => {
                                u.say("备份中断，请重试。");
                                return;
                            }
                        };
                        // Only ciphertext crosses the switch to the system file chooser.
                        u.busy.set(true);
                        u.say("");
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
                                u.say("加密备份已保存");
                            }
                            Ok(false) => (),
                            Err(e) => u.say(e),
                        }
                    })
                });
            })),
    )
}

fn import(u: Ui) -> AnyElement {
    let Some((kind, uri)) = u.document.get() else {
        return content(panel().child(note("请重新选择文件。")));
    };
    let password = secret();
    let mut form = panel().child(label(
        if kind == Pick::Qr {
            "导入二维码"
        } else {
            "恢复账户"
        },
        28.,
        INK,
        FontWeight::BOLD,
    ));
    if kind == Pick::Backup {
        form = form
            .child(note("输入导出时设置的备份密码。恢复将跳过重复账号。"))
            .child(field(
                u,
                "备份密码",
                "无密码的 2FAS 文件可留空",
                password,
                true,
            ));
    }
    content(form.child(button(
        if kind == Pick::Qr {
            "读取并添加账户"
        } else {
            "恢复到账户库"
        },
        true,
        move || {
            if u.busy.get_untracked() {
                return;
            }
            u.touch();
            let stamp = u.generation.get();
            let uri = uri.clone();
            let password = password.get_untracked();
            u.busy.set(true);
            u.say("正在读取文件…");
            u.owner.run(|| {
                spawn(async move {
                    let result = blocking(move || match kind {
                        Pick::Qr => {
                            qr::from_bytes(&platform::read_document(&uri, 16 * 1024 * 1024)?)
                                .map(|a| vec![a])
                        }
                        Pick::Backup => vault::read_backup_bytes(
                            &mut platform::read_document(&uri, vault::LIMIT as i32)?,
                            &password,
                        ),
                    })
                    .await;
                    if stamp != u.generation.get() {
                        return;
                    }
                    u.busy.set(false);
                    if u.page.get_untracked() != Page::Import {
                        return;
                    }
                    let rows = result
                        .map_err(|_| "读取文件中断。".to_string())
                        .and_then(|r| r);
                    u.saved(rows.and_then(|a| u.edit(|v| v.merge(a))), Page::Home);
                })
            });
        },
    )))
}
