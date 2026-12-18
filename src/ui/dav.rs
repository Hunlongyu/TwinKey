use super::*;
use crate::webdav::{self, Config};
use twinkey_core::language::text as tr;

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
        let Some((config, id, accounts)) = self.session.with(|s| s.next_upload()) else {
            return;
        };
        let cancelled = self.dav_cancelled.with(|flag| flag.clone());
        self.dav_task.set(Task::Upload);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(move || webdav::upload(&config, id, &accounts))
                    .await
                    .map_err(|_| {
                        tr("备份中断，请重试。", "Backup interrupted. Try again.").to_owned()
                    })
                    .and_then(|result| result);
                self.dav_task.set(Task::Idle);
                if !cancelled.load(Ordering::Relaxed) {
                    match result.and_then(|()| self.session.with(|s| s.uploaded(id))) {
                        Ok(()) => {
                            if self.page.get_untracked() == Page::WebDav
                                && self.session.with(|s| {
                                    s.webdav.as_ref().is_some_and(|b| b.pending.is_empty())
                                })
                            {
                                self.toaster
                                    .status(tr("WebDAV 备份已完成。", "WebDAV backup complete."));
                            }
                        }
                        Err(e) => {
                            self.toaster.show(twinkey_core::localized_format!(
                                "WebDAV 备份未完成。{e} 可在设置中重试。",
                                "WebDAV backup incomplete. {e} Retry from the Settings tab."
                            ));
                            return;
                        }
                    }
                    self.changed();
                }
                self.upload_pending();
            })
        });
    }

    fn restore_dav(self, config: Config) {
        if self.dav_task.get_untracked() != Task::Idle || !self.touch() {
            return;
        }
        let cancelled = self.dav_cancelled.with(|flag| flag.clone());
        let worker_flag = cancelled.clone();
        self.dav_task.set(Task::Restore);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(move || webdav::restore(&config, &worker_flag))
                    .await
                    .map_err(|_| {
                        tr("恢复中断，请重试。", "Restore interrupted. Try again.").to_owned()
                    })
                    .and_then(|result| result);
                self.dav_task.set(Task::Idle);
                if !cancelled.load(Ordering::Relaxed) {
                    match result
                        .and_then(|accounts| self.session.with(|s| s.restore_webdav(accounts)))
                    {
                        Ok(n) => {
                            self.changed();
                            if self.page.get_untracked() == Page::WebDav {
                                self.go(Page::Home);
                            }
                            self.toaster.status(if n == 0 {
                                tr(
                                    "恢复完成，没有新账户。",
                                    "Restore complete. No new accounts.",
                                )
                                .into()
                            } else {
                                twinkey_core::localized_format!(
                                    "已从 WebDAV 恢复 {n} 个账户",
                                    "Restored {n} accounts from WebDAV"
                                )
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
    let body = view().child(dynamic(move || {
        u.revision.get();
        let directory = u
            .session
            .with(|s| s.webdav.as_ref().map(|b| b.config.directory.clone()));
        match directory {
            Some(directory) => configured(u, directory),
            None => setup(u),
        }
    }));
    sheet(
        u,
        tr("WebDAV 自动备份", "WebDAV automatic backup"),
        Page::Vault,
        body,
    )
}

fn actions(u: Ui, buttons: impl Fn() -> View + 'static) -> View {
    view()
        .gap(px(10.))
        .child(dynamic(move || match u.dav_task.get() {
            Task::Upload => {
                view().child(note(tr("正在上传加密备份…", "Uploading encrypted backup…")))
            }
            Task::Restore => view().child(note(tr(
                "正在下载并验证备份…",
                "Downloading and verifying backup…",
            ))),
            Task::Idle => buttons(),
        }))
}

fn configured(u: Ui, directory: String) -> View {
    let pending = u
        .session
        .with(|s| s.webdav.as_ref().map_or(0, |b| b.pending.len()));
    let status = if pending == 0 {
        tr("已启用 · 没有待传账户", "Enabled · All accounts backed up").into()
    } else {
        twinkey_core::localized_format!(
            "已启用 · {pending} 批待备份",
            "Enabled · {pending} batches pending"
        )
    };
    view()
        .gap(px(14.))
        .child(label(status, 16., INK, FontWeight::SEMIBOLD))
        .child(note(directory))
        .child(actions(u, move || {
            let mut buttons = view().gap(px(10.));
            if pending > 0 {
                buttons = buttons.child(primary(
                    tr("重试待传备份", "Retry pending backup"),
                    move || {
                        if u.touch() {
                            u.upload_pending();
                        }
                    },
                ));
            }
            buttons
                .child(secondary(
                    tr("从 WebDAV 恢复", "Restore from WebDAV"),
                    move || {
                        if let Some(config) = u
                            .session
                            .with(|s| s.webdav.as_ref().map(|b| b.config.clone()))
                        {
                            u.restore_dav(config);
                        }
                    },
                ))
                .child(secondary(
                    tr("关闭自动备份", "Disable automatic backup"),
                    move || {
                        if !u.touch() {
                            return;
                        }
                        match u.session.with(|s| s.configure_webdav(None)) {
                            Ok(()) => {
                                u.changed();
                                u.toaster.status(tr(
                                    "自动备份已关闭，远端文件已保留。",
                                    "Automatic backup disabled. Remote files were kept.",
                                ));
                            }
                            Err(e) => u.toaster.show(e),
                        }
                    },
                ))
        }))
}

fn setup(u: Ui) -> View {
    let directory = signal(String::new());
    let username = signal(String::new());
    let password = signal(String::new());
    let backup = signal(String::new());
    let confirm = signal(String::new());
    let mode = signal(0usize);
    let submit = move || {
        if !u.touch() || u.dav_task.get_untracked() != Task::Idle {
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
            u.toaster.show(tr(
                "两次输入的备份密码不一致。",
                "Backup passwords do not match.",
            ));
        } else {
            match u.session.with(|s| s.configure_webdav(Some(config))) {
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
        .child(
            row()
                .gap(px(6.))
                .child(choice(u, tr("自动备份", "Automatic backup"), 0, mode))
                .child(choice(u, tr("恢复账户", "Restore accounts"), 1, mode)),
        )
        .child(dynamic(move || {
            if mode.get() == 0 {
                note(tr("首次备份所有账户，以后在新增账户或修改图标时自动备份。", "Back up all accounts now, then automatically back up new accounts and icon changes."))
            } else {
                note(tr("填写备份时的 WebDAV 地址和密码。TwinKey 会找到备份并合并账户，跳过重复项。", "Enter the WebDAV address and password used for backup. TwinKey will merge accounts and skip duplicates."))
            }
        }))
        .child(field(
            u,
            tr("WebDAV 地址", "WebDAV address"),
            "https://dav.example.com/dav/",
            directory,
            false,
        ))
        .child(field(u, tr("WebDAV 用户名", "WebDAV username"), tr("匿名访问可留空", "Optional for anonymous access"), username, false))
        .child(field(
            u,
            tr("WebDAV 密码", "WebDAV password"),
            tr("服务器密码或应用密码", "Server or app password"),
            password,
            true,
        ))
        .child(field(
            u,
            tr("备份密码", "Backup password"),
            tr(vault::BACKUP_PASSWORD_HINT, "At least 8 characters"),
            backup,
            true,
        ))
        .child(when(
            move || mode.get() == 0,
            move || field(u, tr("确认备份密码", "Confirm backup password"), tr("再次输入备份密码", "Re-enter backup password"), confirm, true),
        ))
        .child(actions(u, move || {
            let title = if mode.get() == 0 {
                tr("启用自动备份", "Enable automatic backup")
            } else {
                tr("恢复到账户库", "Restore to vault")
            };
            view().child(primary(title, submit))
        }))
}
