use super::*;
use twinkey_core::webdav::{self, Config};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Task {
    Idle,
    Upload,
    Restore,
}

impl Ui {
    pub(super) fn upload_pending(self) {
        if self.dav_task.get_untracked() != Task::Idle {
            return;
        }
        let Some((config, id, accounts)) = self.vault.with(|s| {
            let v = s.as_ref()?;
            v.webdav.as_ref()?.next(&v.accounts)
        }) else {
            return;
        };
        if !self.tls_ready {
            self.toaster.show("系统证书初始化失败，请重新打开应用。");
            return;
        }
        let cancelled = self.dav_cancel.get();
        self.dav_task.set(Task::Upload);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(move || webdav::upload(&config, id, &accounts))
                    .await
                    .map_err(|_| "备份中断，请重试。".to_owned())
                    .and_then(|result| result);
                self.dav_task.set(Task::Idle);
                if !cancelled.load(Ordering::Relaxed) {
                    match result.and_then(|()| {
                        self.vault
                            .with(|s| s.as_mut().ok_or("请先解锁账户库。")?.uploaded(id))
                    }) {
                        Ok(()) => {
                            if self.page.get_untracked() == Page::WebDav
                                && self.vault.with(|v| {
                                    v.as_ref()
                                        .and_then(|v| v.webdav.as_ref())
                                        .is_some_and(|b| b.pending.is_empty())
                                })
                            {
                                self.toaster.show("WebDAV 备份已完成。");
                            }
                        }
                        Err(e) => {
                            self.toaster
                                .show(format!("WebDAV 备份未完成。{e} 可在账户库中重试。"));
                            return;
                        }
                    }
                    if self.page.get_untracked() == Page::WebDav {
                        self.changed();
                    }
                }
                self.upload_pending();
            })
        });
    }

    fn restore_dav(self, config: Config) {
        if self.dav_task.get_untracked() != Task::Idle || !self.tls_ready {
            return;
        }
        let cancelled = self.dav_cancel.get();
        let worker_flag = cancelled.clone();
        self.dav_task.set(Task::Restore);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(move || webdav::restore(&config, &worker_flag))
                    .await
                    .map_err(|_| "恢复中断，请重试。".to_owned())
                    .and_then(|result| result);
                self.dav_task.set(Task::Idle);
                if !cancelled.load(Ordering::Relaxed) {
                    match result.and_then(|accounts| {
                        self.vault
                            .with(|s| s.as_mut().ok_or("请先解锁账户库。")?.merge(accounts, false))
                    }) {
                        Ok(n) => {
                            self.changed();
                            if self.page.get_untracked() == Page::WebDav {
                                self.go(Page::Home);
                            }
                            self.toaster.show(if n == 0 {
                                "恢复完成，没有新账户。".into()
                            } else {
                                format!("已从 WebDAV 恢复 {n} 个账户")
                            });
                        }
                        Err(e) => self.toaster.show(e),
                    }
                }
                self.upload_pending();
            })
        });
    }
}

pub(super) fn page(u: Ui) -> AnyElement {
    let directory = u.vault.with(|s| {
        s.as_ref()?
            .webdav
            .as_ref()
            .map(|b| b.config.directory.clone())
    });
    let body = if !u.tls_ready {
        view().child(note("系统证书初始化失败，请重新打开应用。"))
    } else if let Some(directory) = directory {
        configured(u, directory)
    } else {
        setup(u)
    };
    content(
        panel()
            .child(label("WebDAV 自动备份", 26., INK, FontWeight::BOLD))
            .child(body),
    )
}

fn actions(u: Ui, buttons: impl Fn() -> View + 'static) -> View {
    view()
        .gap(px(10.))
        .child(dynamic(move || match u.dav_task.get() {
            Task::Upload => view().child(note("正在上传加密备份…")),
            Task::Restore => view().child(note("正在下载并验证备份…")),
            Task::Idle => buttons(),
        }))
}

fn configured(u: Ui, directory: String) -> View {
    let pending = u.vault.with(|s| {
        s.as_ref()
            .and_then(|v| v.webdav.as_ref())
            .map_or(0, |b| b.pending.len())
    });
    let status = if pending == 0 {
        "已启用 · 没有待传账户".into()
    } else {
        format!("已启用 · {pending} 批待备份")
    };
    view()
        .gap(px(14.))
        .child(label(status, 16., INK, FontWeight::SEMIBOLD))
        .child(note(directory))
        .child(actions(u, move || {
            let mut buttons = view().gap(px(10.));
            if pending > 0 {
                buttons = buttons.child(button("重试待传备份", true, move || {
                    u.touch();
                    u.upload_pending();
                }));
            }
            buttons
                .child(button("从 WebDAV 恢复", false, move || {
                    if let Some(config) = u
                        .vault
                        .with(|s| s.as_ref()?.webdav.as_ref().map(|b| b.config.clone()))
                    {
                        u.restore_dav(config);
                    }
                }))
                .child(button("关闭自动备份", false, move || {
                    u.touch();
                    match u.edit(|s| s.configure_webdav(None)) {
                        Ok(()) => {
                            u.changed();
                            u.toaster.show("自动备份已关闭，远端文件已保留。");
                        }
                        Err(e) => u.toaster.show(e),
                    }
                }))
        }))
}

fn setup(u: Ui) -> View {
    let directory = signal(String::new());
    let username = signal(String::new());
    let password = secret();
    let backup = secret();
    let confirm = secret();
    let mode = signal(0usize);
    let submit = move || {
        u.touch();
        if u.dav_task.get_untracked() != Task::Idle {
            return;
        }
        let config = Config::new(
            &directory.get_untracked(),
            &username.get_untracked(),
            &password.get_untracked(),
            &backup.get_untracked(),
        );
        let config = match config {
            Ok(c) => c,
            Err(e) => {
                u.toaster.show(e);
                return;
            }
        };
        if mode.get_untracked() == 1 {
            u.restore_dav(config);
        } else if !backup.with_untracked(|p| confirm.with_untracked(|c| p == c)) {
            u.toaster.show("两次输入的备份密码不一致。");
        } else {
            match u.edit(|s| s.configure_webdav(Some(config))) {
                Ok(()) => {
                    u.changed();
                    u.upload_pending();
                }
                Err(e) => u.toaster.show(e),
            }
        }
    };
    view()
        .gap(px(12.))
        .child(dynamic(move || {
            row()
                .gap(px(6.))
                .child(button("自动备份", mode.get() == 0, move || mode.set(0)))
                .child(button("恢复账户", mode.get() == 1, move || mode.set(1)))
        }))
        .child(dynamic(move || {
            if mode.get() == 0 {
                note("首次备份所有账户，以后在新增账户或修改图标时自动备份。")
            } else {
                note("填写备份时的 WebDAV 地址和密码。TwinKey 会找到备份并合并账户，跳过重复项。")
            }
        }))
        .child(field(
            u,
            "WebDAV 地址",
            "https://dav.example.com/dav/",
            directory,
            false,
        ))
        .child(field(u, "WebDAV 用户名", "匿名访问可留空", username, false))
        .child(field(
            u,
            "WebDAV 密码",
            "服务器密码或应用密码",
            password,
            true,
        ))
        .child(field(
            u,
            "备份密码",
            vault::BACKUP_PASSWORD_HINT,
            backup,
            true,
        ))
        .child(when(
            move || mode.get() == 0,
            move || field(u, "确认备份密码", "再次输入备份密码", confirm, true),
        ))
        .child(actions(u, move || {
            let title = if mode.get() == 0 {
                "启用自动备份"
            } else {
                "恢复到账户库"
            };
            view().child(button(title, true, submit))
        }))
}
