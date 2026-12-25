use nsh_core::prelude::*;
#[cfg(target_os = "android")]
#[path = "../../ui/feedback.rs"]
mod feedback;
#[cfg(any(target_os = "android", test))]
mod incoming;
#[cfg(target_os = "android")]
#[path = "../../ui/otp.rs"]
mod otp;
#[cfg(target_os = "android")]
#[path = "../../ui/password.rs"]
mod password;
#[cfg(target_os = "android")]
mod platform;
#[cfg(target_os = "android")]
#[path = "../../ui/settings.rs"]
mod settings;
#[cfg(target_os = "android")]
mod store;
#[cfg(target_os = "android")]
#[path = "../../ui/theme.rs"]
mod theme;
#[cfg(target_os = "android")]
mod ui;

#[native_module("twinkey/mobile")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    #[cfg(target_os = "android")]
    {
        ui::root()
    }
    #[cfg(not(target_os = "android"))]
    {
        text("TwinKey")
    } // NSH's desktop metadata builder registers the same root.
}

#[cfg(target_os = "android")]
nsh::main!(
    nsh_core::element::Root::of::<App>()
        .app_id("io.github.hunlongyu.twinkey")
        // NSH delivers its private copies of content:// documents as file URLs.
        .url_schemes(["file"])
        .appearance(nsh_core::element::Appearance::System)
);
