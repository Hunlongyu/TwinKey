use nsh_core::{
    canvas::{LineCap, LineJoin},
    prelude::*,
};

pub const INK: u32 = 0x202937;
pub const ACCENT_DARK: u32 = 0x294780;
pub const ACCENT: u32 = 0x365caa;
pub const HEADER: u32 = 0xe9edf4;
pub const PRESSED: u32 = 0xdbe5f5;
pub const FIELD_BORDER: u32 = 0x8995a7;
pub const TINT: u32 = 0xeef3fb;
pub const PAPER: u32 = 0xf5f6f8;
pub const MUTED: u32 = 0x586579;
pub const LINE: u32 = 0xdfe4eb;
pub const WHITE: u32 = 0xffffff;

pub fn label(value: impl Into<String>, size: f32, color: u32, weight: FontWeight) -> Text {
    let value = value.into();
    let family = if value.is_ascii() {
        "Segoe UI"
    } else {
        "Microsoft YaHei UI"
    };
    text(value)
        .font_family(family)
        .text_size(px(size))
        .font_weight(weight)
        .text_color(rgb(color))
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
pub fn icon(name: &str, size: f32, color: u32) -> AnyElement {
    let path = match name {
        "brand" => {
            return mark(size, |p| {
                // The inner contour runs in reverse to leave the key-shaped check transparent.
                p.fill_color(rgb(color)).fill_svg(concat!(
                    "M12 0.9 Q10.6 0.9 3 4.5 Q2.1 5 2.1 6.2 L2.1 9.3 ",
                    "Q1.8 18 11.5 22.9 Q12 23.2 12.5 22.9 Q22.2 18 21.9 9.3 ",
                    "L21.9 6.2 Q21.9 5 21 4.5 C17.1 2.4 12.7 0.9 12 0.9 Z ",
                    "M5.6 12.5 Q5.2 12.1 5.6 11.7 L6.8 10.5 Q7.2 10.1 7.6 10.5 ",
                    "L10.7 13.5 L17.2 6.9 Q17.6 6.5 18 6.9 L19.4 8.4 ",
                    "Q19.7 8.7 19.4 9.1 L19 9.5 Q18.8 9.7 18.5 9.5 L18.1 9.1 ",
                    "L17.2 10 L17.8 10.6 Q18 10.8 17.8 11 L17.2 11.6 ",
                    "Q17 11.8 16.7 11.6 L16.2 11.1 L10.6 16.8 Q10.2 17.2 9.8 16.8 Z"
                ))
            });
        }
        "plus" => "M12 4v16M4 12h16",
        "minimize" => "M4 12h16",
        "close" => "M5 5l14 14M19 5L5 19",
        "search" => "M16 16l5 5M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0",
        "vault" => "M4 4h16v16H4zM2 8h4M2 16h4M16 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
        "codes" => "M3 5h7v6H3zM14 5h7v6h-7zM3 15h7v5H3zM14 15h7v5h-7z",
        "back" => "M14 5l-7 7 7 7",
        "next" => "M9 5l7 7-7 7",
        "star" => "M12 2.8l2.8 5.8 6.4.9-4.6 4.5 1.1 6.3-5.7-3-5.7 3 1.1-6.3-4.6-4.5 6.4-.9z",
        "file" => "M5 3h9l5 5v13H5zM14 3v6h5M8 14h8M8 17h5",
        "restore" => "M3 10a9 9 0 1 1 1 8M3 4v6h6M12 8v5l3 2",
        "qr" => "M3 3h6v6H3zM15 3h6v6h-6zM3 15h6v6H3zM14 14h3v3h4v4M14 20v1",
        _ => "M5 12l4 4 10-10",
    };
    mark(size, |p| {
        p.stroke_color(rgb(color))
            .line_width(1.7)
            .line_cap(LineCap::Round)
            .line_join(LineJoin::Round)
            .stroke_svg(path)
    })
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
                .outline_color(rgb(ACCENT))
        })
        .on_press(action)
}
pub fn primary(name: &'static str, action: impl Fn() + 'static) -> View {
    clickable(
        center()
            .h(px(43.))
            .px(px(16.))
            .rounded(px(8.))
            .bg(rgb(ACCENT))
            .hover(|s| s.bg(rgb(ACCENT_DARK)))
            .child(label(name, 14., WHITE, FontWeight::SEMIBOLD)),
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
            .border_color(rgb(LINE))
            .bg(rgb(WHITE))
            .hover(|s| s.bg(rgb(TINT)))
            .child(label(name, 13., INK, FontWeight::MEDIUM)),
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
        .bg(rgb(TINT))
        .child(content)
}
