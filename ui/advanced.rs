use crate::theme::*;
use nsh_base::{number_input, radio, radio_group};
use nsh_core::{geometry::Axis, prelude::*};
use twinkey_core::{account::Hash, language::text as tr};

const HEIGHT: f32 = if cfg!(target_os = "android") {
    48.
} else {
    36.
};
const MIN_SECONDS: f64 = 1.;
const MAX_SECONDS: f64 = 300.;

/// The form owns the values so folding the options or switching tabs keeps edits.
#[derive(Clone, Copy)]
pub(super) struct Parameters {
    hash: Signal<Hash>,
    digits: Signal<u8>,
    period: Signal<Option<f64>>,
}

impl Parameters {
    pub(super) fn new() -> Self {
        Self {
            hash: signal(Hash::SHA1),
            digits: signal(6),
            period: signal(Some(30.)),
        }
    }

    /// Reveal the inline error even if the user folded the form before saving.
    pub(super) fn read(self, expanded: Signal<bool>) -> Option<(Hash, u8, u32)> {
        let Some(seconds) = valid_seconds(self.period.get_untracked()) else {
            expanded.set(true);
            return None;
        };
        Some((
            self.hash.get_untracked(),
            self.digits.get_untracked(),
            seconds,
        ))
    }

    pub(super) fn controls(self, touch: impl Fn() -> bool + Copy + 'static) -> View {
        view()
            .gap(px(12.))
            .child(choices(
                tr("散列算法", "Hash algorithm"),
                self.hash,
                [
                    (Hash::SHA1, "SHA1"),
                    (Hash::SHA256, "SHA256"),
                    (Hash::SHA512, "SHA512"),
                ],
                touch,
            ))
            .child(choices(
                tr("验证码位数", "Code length"),
                self.digits,
                [(6, tr("6 位", "6 digits")), (8, tr("8 位", "8 digits"))],
                touch,
            ))
            .child(period_field(self.period, touch))
    }
}

fn field(title: &'static str) -> View {
    view().gap(px(6.)).child(
        text(title)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(INK),
    )
}

fn choices<T: Copy + Eq + 'static, const N: usize>(
    title: &'static str,
    selected: Signal<T>,
    options: [(T, &'static str); N],
    touch: impl Fn() -> bool + Copy + 'static,
) -> View {
    let group = radio_group()
        .accessibility_label(title)
        .axis(Axis::Horizontal)
        .flex_row()
        .gap(px(4.))
        .p(px(3.))
        .rounded(px(10.))
        .bg(TINT);
    field(title).child(
        group.children(options.into_iter().map(move |(value, name)| {
            let checked = move || selected.get() == value;
            radio()
                .accessibility_label(name)
                .checked(checked)
                .on_change(move |_: &bool| {
                    if touch() {
                        selected.set(value);
                    }
                })
                .flex_1()
                .min_h(px(HEIGHT))
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .cursor_pointer()
                .bg(move || if checked() { SURFACE } else { TINT })
                .hover(|s| s.bg(SURFACE))
                .focus_visible(|s| {
                    s.outline(px(2.))
                        .outline_offset(px(-2.))
                        .outline_color(ACCENT)
                })
                .child(
                    text(name)
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || if checked() { ACCENT } else { MUTED }),
                )
        })),
    )
}

fn valid_seconds(value: Option<f64>) -> Option<u32> {
    value
        .filter(|v| (MIN_SECONDS..=MAX_SECONDS).contains(v) && v.fract() == 0.)
        .map(|v| v as u32)
}

fn period_error() -> &'static str {
    tr(
        "有效期请输入 1–300 的整数。",
        "Enter a whole number from 1 to 300 seconds.",
    )
}

fn period_field(period: Signal<Option<f64>>, touch: impl Fn() -> bool + 'static) -> View {
    let title = tr("有效期（秒）", "Period (seconds)");
    let help = element_ref();
    let invalid = move || valid_seconds(period.get()).is_none();
    let step = |s: nsh_core::element::StyleRefinement| {
        s.size(px(HEIGHT))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .bg(TINT)
            .cursor_pointer()
    };
    let symbol = |value: &'static str| text(value).text_size(px(21.)).text_color(ACCENT);
    let input = number_input()
        .accessibility_label(title)
        .accessibility_described_by(help)
        .value(move || period.get())
        // NSH clamps on blur. Extend the step bounds to include an out-of-range
        // edit so Save rejects it instead of silently changing the TOTP period.
        .min(move || Some(period.get().unwrap_or(MIN_SECONDS).min(MIN_SECONDS)))
        .max(move || Some(period.get().unwrap_or(MAX_SECONDS).max(MAX_SECONDS)))
        .step(1.)
        .on_change(move |value: &Option<f64>| {
            if touch() {
                period.set(*value);
            }
        })
        .flex_row()
        .items_center()
        .rounded(px(10.))
        .p(px(3.))
        .bg(SURFACE)
        .border_1()
        .border_color(LINE)
        .focus_within(|s| s.border_color(ACCENT))
        .decrement_button(symbol("−"))
        .increment_button(symbol("+"))
        .decrement_button_style(step)
        .increment_button_style(step)
        .decrement_button_class("disabled:opacity-40 active:opacity-70")
        .increment_button_class("disabled:opacity-40 active:opacity-70")
        .input_style(|s| {
            s.flex_1()
                .min_w(px(0.))
                .h(px(HEIGHT))
                .text_center()
                .text_size(px(16.))
                .text_color(INK)
                .caret_color(ACCENT)
        });
    field(title).child(input).child(
        text(move || {
            if invalid() {
                period_error()
            } else {
                tr("1–300 秒", "1–300 seconds")
            }
        })
        .element_ref(&help)
        .text_size(px(13.))
        .text_color(move || {
            if invalid() {
                AdaptiveColor::rgb(0xb42318, 0xffb4ac)
            } else {
                MUTED
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::valid_seconds;

    #[test]
    fn period_requires_whole_seconds_in_range() {
        for value in [1, 30, 300] {
            assert_eq!(valid_seconds(Some(f64::from(value))), Some(value));
        }
        assert_eq!(valid_seconds(None), None);
        for value in [-1., 0., 0.5, 30.5, 300.1, 301., f64::INFINITY, f64::NAN] {
            assert_eq!(valid_seconds(Some(value)), None);
        }
    }
}
