use super::*;
use nsh_core::element::{Image, ImageSrc};
use serde::{Deserialize, Serialize};
use twinkey_core::icon::{CustomIcon, ICON_SIDE, INPUT_LIMIT};
use twinkey_core::language::text as tr;

#[derive(Serialize, Deserialize)]
struct Draft {
    issuer: String,
    name: String,
    favorite: bool,
    custom: Option<CustomIcon>,
}

pub(super) struct Picked {
    pub(super) id: u64,
    draft: Zeroizing<Vec<u8>>,
    file: Result<Option<String>>,
}

pub(super) fn image(icon: &CustomIcon) -> Image {
    nsh_core::element::image(ImageSrc::rgba(ICON_SIDE, ICON_SIDE, icon.pixels.clone()))
        .w(px(36.))
        .h(px(36.))
        .flex_shrink_0()
}

pub(super) fn page(u: Ui, id: u64) -> AnyElement {
    let Some(mut draft) = u.vault.with(|v| {
        let a = v.as_ref()?.accounts.iter().find(|a| a.id == id)?;
        Some(Draft {
            issuer: a.issuer.clone(),
            name: a.name.clone(),
            favorite: a.favorite,
            custom: a.icon.custom.clone(),
        })
    }) else {
        u.picked_icon.replace(None);
        return content(panel().child(note(tr("找不到账户。", "Account not found."))));
    };
    let mut uri = None;
    if let Some(mut picked) = u.picked_icon.replace(None)
        && picked.id == id
    {
        match u.edit(|v| v.open_edit(&mut picked.draft)) {
            Ok(saved) => {
                draft = saved;
                match picked.file {
                    Ok(file) => uri = file,
                    Err(e) => u.toaster.show(e),
                }
            }
            Err(e) => u.toaster.show(e),
        }
    }

    let issuer = signal(draft.issuer);
    let name = signal(draft.name);
    let favorite = signal(draft.favorite);
    let custom = signal(draft.custom);
    let loading = signal(uri.is_some());
    if let Some(uri) = uri {
        spawn(async move {
            let result = blocking(move || {
                CustomIcon::from_bytes(&platform::read_document(&uri, INPUT_LIMIT as i32)?)
            })
            .await;
            loading.set(false);
            match result {
                Ok(Ok(icon)) => custom.set(Some(icon)),
                Ok(Err(e)) => u.toaster.show(e),
                Err(_) => u.toaster.show(tr(
                    "图标读取中断，请重试。",
                    "Icon read interrupted. Try again.",
                )),
            }
        });
    }
    let choose = move || {
        if loading.get_untracked() {
            return;
        }
        let draft = match u.edit(|v| {
            v.seal_edit(&Draft {
                issuer: issuer.get_untracked(),
                name: name.get_untracked(),
                favorite: favorite.get_untracked(),
                custom: custom.get_untracked(),
            })
        }) {
            Ok(draft) => draft,
            Err(e) => {
                u.toaster.show(e);
                return;
            }
        };
        loading.set(true);
        u.owner.run(|| {
            spawn(async move {
                let file = platform::choose_document("image/*", false).await;
                let page = u.page.get_untracked();
                if page == Page::Locked || page == Page::Edit(id) {
                    u.picked_icon.replace(Some(Picked { id, draft, file }));
                    if page == Page::Edit(id) {
                        u.page.update(|page| *page = Page::Edit(id));
                    }
                }
            })
        });
    };
    content(
        panel()
            .child(label(
                tr("管理账户", "Manage account"),
                26.,
                INK,
                FontWeight::BOLD,
            ))
            .child(
                row()
                    .gap(px(10.))
                    .child(dynamic(move || match custom.get() {
                        Some(icon) => image(&icon).into_element(),
                        None => view()
                            .w(px(36.))
                            .h(px(36.))
                            .rounded(px(8.))
                            .items_center()
                            .justify_center()
                            .bg(rgb(TINT))
                            .child(label(
                                issuer.get().chars().next().unwrap_or('T').to_string(),
                                18.,
                                BLUE,
                                FontWeight::SEMIBOLD,
                            ))
                            .into_element(),
                    }))
                    .child(
                        when(
                            move || loading.get(),
                            || note(tr("正在读取图标…", "Reading icon…")),
                        )
                        .otherwise(move || button(tr("更换图标", "Change icon"), false, choose)),
                    )
                    .child(when(
                        move || !loading.get() && custom.with(|c| c.is_some()),
                        move || {
                            button(
                                tr("恢复默认图标", "Restore default icon"),
                                false,
                                move || custom.set(None),
                            )
                        },
                    )),
            )
            .child(field(u, tr("服务名称", "Service name"), "", issuer, false))
            .child(field(u, tr("账户名", "Account name"), "", name, false))
            .child(dynamic(move || {
                button(
                    if favorite.get() {
                        tr("已收藏 · 取消收藏", "Favorited · Remove from favorites")
                    } else {
                        tr("收藏账户", "Favorite account")
                    },
                    false,
                    move || favorite.update(|v| *v = !*v),
                )
            }))
            .child(button(
                tr("保存更改", "Save changes"),
                true,
                move || {
                    if loading.get_untracked() {
                        return;
                    }
                    match u.edit(|v| {
                        v.update(|list| {
                            let a = list
                                .iter_mut()
                                .find(|a| a.id == id)
                                .ok_or(tr("找不到账户。", "Account not found."))?;
                            a.issuer = issuer.get_untracked().trim().into();
                            a.name = name.get_untracked().trim().into();
                            a.favorite = favorite.get_untracked();
                            a.icon.set(custom.get_untracked());
                            a.validate()
                        })
                    }) {
                        Ok(()) => {
                            u.go(Page::Home);
                            u.toaster.show(tr("已保存更改", "Changes saved"));
                            u.upload_pending();
                        }
                        Err(e) => u.toaster.show(e),
                    }
                },
            ))
            .child(button(
                tr("删除账户", "Delete account"),
                false,
                move || u.go(Page::Delete(id)),
            )),
    )
}
