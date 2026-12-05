use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::{Image, image},
    prelude::*,
};

pub use crate::theme::*;

pub fn label(
    value: impl Into<String>,
    size: f32,
    color: AdaptiveColor,
    weight: FontWeight,
) -> Text {
    text(value.into())
        .font_family("system-ui")
        .text_size(px(size))
        .font_weight(weight)
        .text_color(color)
}
pub fn row() -> View {
    view().flex_row().items_center()
}
pub fn center() -> View {
    view().items_center().justify_center()
}
fn mark(size: f32, draw: impl FnOnce(Painter) -> Painter) -> AnyElement {
    let scale = size / 24.;
    canvas(draw(Painter::new().scale(scale, scale)))
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .into_element()
}
pub fn brand_icon(size: f32) -> Image {
    let png = data_encoding::BASE64.encode(include_bytes!("../assets/twinkey-title.png"));
    image(format!("data:image/png;base64,{png}"))
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
}
pub fn icon(name: &str, size: f32, color: AdaptiveColor) -> AnyElement {
    let path = match name {
        "plus" => "M12 4v16M4 12h16",
        "minimize" => "M4 12h16",
        "close" => "M5 5l14 14M19 5L5 19",
        "search" => "M16 16l5 5M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0",
        "settings" => {
            "M3 7h5M12 7h9M3 17h10M17 17h4M12 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M17 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
        }
        "codes" => "M3 5h7v6H3zM14 5h7v6h-7zM3 15h7v5H3zM14 15h7v5h-7z",
        "back" => "M14 5l-7 7 7 7",
        "next" => "M9 5l7 7-7 7",
        "star" => "M12 2.8l2.8 5.8 6.4.9-4.6 4.5 1.1 6.3-5.7-3-5.7 3 1.1-6.3-4.6-4.5 6.4-.9z",
        "file" => "M5 3h9l5 5v13H5zM14 3v6h5M8 14h8M8 17h5",
        "cloud" => {
            "M6 18a4 4 0 0 1-1-7.9 6.5 6.5 0 0 1 12.5-2A5 5 0 0 1 18 18M12 20V11m-3 3 3-3 3 3"
        }
        "export" => "M4 13v7h16v-7M12 15V3m-4 4 4-4 4 4",
        "restore" => "M3 10a9 9 0 1 1 1 8M3 4v6h6M12 8v5l3 2",
        "qr" => "M3 3h6v6H3zM15 3h6v6h-6zM3 15h6v6H3zM14 14h3v3h4v4M14 20v1",
        _ => "M5 12l4 4 10-10",
    };
    dynamic(move || {
        mark(size, |p| {
            p.stroke_color(resolved(color))
                .line_width(1.7)
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .stroke_svg(path)
        })
    })
    .into_element()
}

pub fn clickable(v: View, name: impl Into<String>, action: impl Fn() + 'static) -> View {
    let name = name.into();
    v.cursor_pointer()
        .role(AccessibilityRole::Button)
        .label(name)
        .focusable(true)
        .focus_visible(|s| {
            s.outline(px(2.))
                .outline_offset(px(-2.))
                .outline_color(ACCENT)
        })
        .on_press(action)
}
pub fn primary(name: &'static str, action: impl Fn() + 'static) -> View {
    clickable(
        center()
            .h(px(43.))
            .px(px(16.))
            .rounded(px(8.))
            .bg(ACCENT)
            .hover(|s| s.bg(ACCENT_DARK))
            .child(label(name, 14., ON_ACCENT, FontWeight::NORMAL)),
        name,
        action,
    )
}
pub fn secondary(name: &'static str, action: impl Fn() + 'static) -> View {
    clickable(
        center()
            .h(px(40.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(LINE)
            .bg(SURFACE)
            .hover(|s| s.bg(TINT))
            .child(label(name, 13., INK, FontWeight::NORMAL)),
        name,
        action,
    )
}
pub fn tile(content: impl IntoElement) -> View {
    center()
        .w(px(36.))
        .h(px(36.))
        .flex_shrink_0()
        .rounded(px(9.))
        .bg(TINT)
        .child(content)
}
