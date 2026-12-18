#![cfg_attr(not(test), windows_subsystem = "windows")]

use nsh_core::element::desktop;
use nsh_core::prelude::*;
#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(windows)]
use nsh_platform_windows as platform;
use twinkey_core::account;
mod design;
#[path = "../ui/feedback.rs"]
mod feedback;
mod logos;
#[path = "../ui/otp.rs"]
mod otp;
#[path = "../ui/password.rs"]
mod password;
mod qr;
mod session;
#[path = "../ui/settings.rs"]
mod settings;
#[cfg(windows)]
mod system_auth;
#[cfg(all(test, windows))]
mod tests;
#[path = "../ui/theme.rs"]
mod theme;
mod ui;
#[cfg(unix)]
mod unix_vault;
#[cfg(windows)]
mod update_install;
#[cfg(windows)]
mod updates;
mod vault;
use twinkey_core::webdav;
#[cfg(all(test, windows))]
#[path = "webdav/tests.rs"]
mod webdav_tests;

const WINDOW_TITLE: &str = "TwinKey · 双钥";
const APP_ID: &str = "local.twinkey.desktop";

#[component]
fn TwinKey() -> impl IntoElement {
    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    #[cfg(windows)]
    {
        attributes.frame = Some(nsh_core::desktop::WindowFrameStyle::None);
    }
    attributes.maximizable = Some(false);
    desktop::window()
        .id("main")
        .title(WINDOW_TITLE)
        .attributes(attributes)
        .default_size(size(px(440.), px(748.)))
        .default_position(nsh_core::desktop::WindowPosition::Center)
        .content(|| {
            let window = desktop::current_window();
            desktop::on_reopen(move || window.focus());
            let english = signal(false);
            let body = ui::root(english);
            let content = view().flex_1().bg(theme::PAPER);
            #[cfg(windows)]
            let content = content.child(dynamic(move || {
                english.get();
                ui::title_bar()
            }));
            content.child(body)
        })
}

fn main() -> impl std::process::Termination {
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<TwinKey>().app_id(APP_ID)),
        platform::AppOptions {
            title: WINDOW_TITLE.into(),
            app_id: APP_ID.into(),
            #[cfg(not(target_os = "macos"))]
            single_instance: true,
            appearance: platform::Appearance::System,
            ..Default::default()
        },
    )
}
