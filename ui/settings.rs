use crate::{feedback::Toaster, theme::*};
use nsh_core::prelude::*;
use twinkey_core::language::{DEVELOPER_URL, PROJECT_URL, text as tr};

fn caption(value: &'static str, size: f32, color: AdaptiveColor, weight: FontWeight) -> Text {
    text(value)
        .text_size(px(size))
        .text_color(color)
        .font_weight(weight)
}

// The three switches echo the settings tab glyph at a larger scale.
pub fn heading() -> View {
    let line = AdaptiveColor::rgb(0x547398, 0x537396);
    let mark = dynamic(move || {
        let p = Painter::new().line_width(2.)
            .line_cap(nsh_core::canvas::LineCap::Round).stroke_color(resolved(line))
            .stroke_svg("M2 7h64M2 21h64M2 35h64")
            .fill_color(resolved(AdaptiveColor::rgb(0xb5daff, 0xadcefa)))
            .fill_svg("M35 7a5 5 0 1 0 10 0a5 5 0 1 0-10 0M13 21a5 5 0 1 0 10 0a5 5 0 1 0-10 0M48 35a5 5 0 1 0 10 0a5 5 0 1 0-10 0");
        canvas(p).w(px(70.)).h(px(42.))
    });
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(18.))
        .py(px(12.))
        .rounded(px(13.))
        .bg(BANNER)
        .child(caption(
            tr("设置", "Settings"),
            27.,
            ON_BANNER,
            FontWeight::BOLD,
        ))
        .child(mark)
}

pub fn section(title: &'static str, rows: View) -> View {
    view()
        .gap(px(7.))
        .child(caption(title, 15., INK, FontWeight::SEMIBOLD))
        .child(rows.rounded(px(12.)).overflow_hidden().bg(SURFACE))
}

pub fn divider() -> View {
    view().h(px(1.)).mx(px(14.)).bg(LINE)
}

fn action(v: View, name: &'static str, press: impl Fn() + 'static) -> View {
    v.cursor_pointer()
        .role(AccessibilityRole::Button)
        .label(name)
        .focusable(true)
        .focus_visible(|s| {
            s.outline(px(2.))
                .outline_offset(px(-2.))
                .outline_color(ACCENT)
        })
        .on_press(press)
}

pub fn entry(
    title: &'static str,
    value: &'static str,
    name: &'static str,
    press: impl Fn() + 'static,
) -> View {
    action(
        view()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .min_h(px(46.))
            .hover(|s| s.bg(TINT))
            .px(px(14.))
            .child(
                view()
                    .flex_1()
                    .child(caption(title, 15., INK, FontWeight::MEDIUM)),
            )
            .child(if value.is_empty() {
                dynamic(|| {
                    canvas(
                        Painter::new()
                            .line_width(1.5)
                            .stroke_color(resolved(MUTED))
                            .stroke_svg("M3 2l5 5-5 5"),
                    )
                    .w(px(12.))
                    .h(px(14.))
                })
                .into_element()
            } else {
                caption(value, 13., ACCENT, FontWeight::NORMAL).into_element()
            }),
        name,
        press,
    )
}

fn option(
    name: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> View {
    action(
        view()
            .flex_1()
            .min_h(px(34.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .accessibility_state(move || nsh_core::AccessibilityState {
                selected: selected(),
                ..Default::default()
            })
            .bg(move || if selected() { SURFACE } else { TINT })
            .child(
                text(name)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || if selected() { ACCENT } else { MUTED }),
            ),
        name,
        press,
    )
}

fn choices(title: &'static str, buttons: View) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .py(px(7.))
        .child(
            view()
                .w(px(82.))
                .child(caption(title, 14., INK, FontWeight::MEDIUM)),
        )
        .child(buttons.flex_1().p(px(3.)).rounded(px(9.)).bg(TINT))
}

pub fn preferences(
    english: Signal<bool>,
    language: impl Fn(bool) + Copy + 'static,
    mode: Signal<Appearance>,
    theme: impl Fn(Appearance) + Copy + 'static,
) -> View {
    let mut modes = view().flex_row().gap(px(4.));
    for (value, name) in [
        (Appearance::System, tr("跟随系统", "System")),
        (Appearance::Light, tr("浅色", "Light")),
        (Appearance::Dark, tr("深色", "Dark")),
    ] {
        modes = modes.child(option(
            name,
            move || mode.get() == value,
            move || theme(value),
        ));
    }
    let languages = view()
        .flex_row()
        .gap(px(4.))
        .child(option(
            "简体中文",
            move || !english.get(),
            move || language(false),
        ))
        .child(option(
            "English",
            move || english.get(),
            move || language(true),
        ));
    section(
        tr("偏好设置", "Preferences"),
        view()
            .child(choices(tr("外观", "Appearance"), modes))
            .child(divider())
            .child(choices(tr("界面语言", "Language"), languages)),
    )
}

pub fn about(rows: View, toaster: Toaster) -> View {
    let link = move |url: &'static str| {
        spawn(async move {
            if !open_url(url).await {
                toaster.show(tr("无法打开链接。", "Could not open link."));
            }
        });
    };
    section(
        tr("关于 TwinKey", "About TwinKey"),
        rows.child(divider())
            .child(entry(
                tr("开发者", "Developer"),
                "Hunlongyu",
                tr("开发者 · Hunlongyu", "Developer · Hunlongyu"),
                move || link(DEVELOPER_URL),
            ))
            .child(divider())
            .child(entry(
                tr("项目地址", "Project"),
                "github.com/Hunlongyu/TwinKey",
                PROJECT_URL,
                move || link(PROJECT_URL),
            )),
    )
}

#[cfg(not(windows))]
pub fn version() -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .min_h(px(46.))
        .px(px(14.))
        .child(caption(
            tr("当前版本", "Version"),
            15.,
            INK,
            FontWeight::MEDIUM,
        ))
        .child(caption(
            env!("CARGO_PKG_VERSION"),
            13.,
            MUTED,
            FontWeight::NORMAL,
        ))
}
