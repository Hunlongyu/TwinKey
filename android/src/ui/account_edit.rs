use super::*;
use nsh_core::element::{Image, ImageSrc};
use serde::{Deserialize, Serialize};
use twinkey_core::icon::{CustomIcon, ICON_SIDE, INPUT_LIMIT};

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
        return content(panel().child(note("找不到账户。")));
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
                Err(_) => u.toaster.show("图标读取中断，请重试。"),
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
            .child(label("管理账户", 26., INK, FontWeight::BOLD))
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
                        when(move || loading.get(), || note("正在读取图标…"))
                            .otherwise(move || button("更换图标", false, choose)),
                    )
                    .child(when(
                        move || !loading.get() && custom.with(|c| c.is_some()),
                        move || button("恢复默认图标", false, move || custom.set(None)),
                    )),
            )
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
                if loading.get_untracked() {
                    return;
                }
                match u.edit(|v| {
                    v.update(|list| {
                        let a = list.iter_mut().find(|a| a.id == id).ok_or("找不到账户。")?;
                        a.issuer = issuer.get_untracked().trim().into();
                        a.name = name.get_untracked().trim().into();
                        a.favorite = favorite.get_untracked();
                        a.icon.set(custom.get_untracked());
                        a.validate()
                    })
                }) {
                    Ok(()) => {
                        u.go(Page::Home);
                        u.toaster.show("已保存更改");
                        u.upload_pending();
                    }
                    Err(e) => u.toaster.show(e),
                }
            }))
            .child(button("删除账户", false, move || {
                u.go(Page::Delete(id))
            })),
    )
}
