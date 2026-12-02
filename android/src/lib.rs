use nsh_core::prelude::*;
#[cfg(target_os = "android")]
mod platform;
#[cfg(target_os = "android")]
mod store;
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
