#![cfg_attr(not(test), windows_subsystem = "windows")]

use nsh_core::element::desktop;
use nsh_core::prelude::*;
use nsh_platform_windows as platform;
mod account;
mod design;
mod external_backup;
mod logos;
mod qr;
mod session;
mod system_auth;
#[cfg(test)]
mod tests;
mod ui;
mod update_install;
mod updates;
mod vault;
mod webdav;

const WINDOW_TITLE: &str = "TwinKey · 双钥";
const APP_ID: &str = "local.twinkey.desktop";

#[component]
fn TwinKey() -> impl IntoElement {
    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    attributes.frame = Some(nsh_core::desktop::WindowFrameStyle::None);
    attributes.maximizable = Some(false);
    desktop::window()
        .id("main")
        .title(WINDOW_TITLE)
        .attributes(attributes)
        .default_size(size(px(440.), px(748.)))
        .content(|| {
            let window = desktop::current_window();
            desktop::on_reopen(move || window.focus());
            view()
                .flex_1()
                .bg(rgb(design::PAPER))
                .child(ui::title_bar())
                .child(ui::root())
        })
}

fn main() -> impl std::process::Termination {
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<TwinKey>().app_id(APP_ID)),
        platform::AppOptions {
            title: WINDOW_TITLE.into(),
            app_id: APP_ID.into(),
            single_instance: true,
            appearance: platform::Appearance::Light,
            ..Default::default()
        },
    )
}
