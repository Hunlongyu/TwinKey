use nsh_base::{SwipeDirection, toast};
use nsh_core::{element::overlay, prelude::*};
use std::time::Duration;

#[derive(Clone, Copy)]
pub struct Toaster(Signal<Option<String>>);

impl Toaster {
    pub fn new() -> Self {
        Self(signal(None))
    }

    pub fn show(self, message: impl Into<String>) {
        // A repeated notification gets a fresh timeout too.
        self.0.update(|visible| *visible = Some(message.into()));
    }

    pub fn clear(self) {
        self.0.set(None);
    }

    pub fn host(self, bottom_margin: impl Fn() -> f32 + Copy + 'static) -> AnyElement {
        dynamic(move || {
            let message = self.0.get()?;
            let seconds = if message.chars().count() > 18 { 6 } else { 3 };
            // The region owns the timer and cancels it when this toast is replaced.
            set_timeout(Duration::from_secs(seconds), move || self.clear());
            Some(
                overlay()
                    .left(move || px(safe_area().left.0 + 16.))
                    .right(move || px(safe_area().right.0 + 16.))
                    .bottom(move || {
                        px(safe_area().bottom.0.max(keyboard_height().0) + bottom_margin())
                    })
                    .items_center()
                    .pointer_events(PointerEvents::BoxNone)
                    .child(
                        toast()
                            .accessibility_label(Some(message.clone().into()))
                            .swipe_direction(Some(SwipeDirection::Down))
                            .on_dismiss_request(move || self.clear())
                            .max_w(px(380.))
                            .rounded(px(10.))
                            .px(px(16.))
                            .py(px(10.))
                            .bg(rgb(0x252f40))
                            .child(
                                text(message)
                                    .font_family("system-ui")
                                    .text_size(px(14.))
                                    .text_color(rgb(0xffffff)),
                            ),
                    ),
            )
        })
    }
}
