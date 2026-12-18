use nsh_core::{AccessibilityValue, TransformKind, prelude::*};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use twinkey_core::language::text as tr;

#[cfg(target_os = "windows")]
const FIGURES: &str = "Cascadia Mono, Consolas, monospace";
#[cfg(not(target_os = "windows"))]
const FIGURES: &str = "system-ui";

pub fn digits(
    count: u8,
    font_size: f32,
    color: AdaptiveColor,
    value: impl Fn() -> String + 'static,
) -> View {
    let code = computed(value);
    let mut number = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .accessible(true)
        .label(move || code.get());
    for i in 0..usize::from(count) {
        if i == usize::from(count) / 2 {
            number = number.child(view().w(px(font_size * 0.34)).flex_shrink_0());
        }
        number = number.child(
            text(move || code.with(|s| s.get(i..i + 1).unwrap_or("").to_owned()))
                .w(px((font_size * 0.64).ceil()))
                .flex_shrink_0()
                .text_center()
                .font_family(FIGURES)
                .tabular_nums()
                .text_size(px(font_size))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .number_of_lines(1)
                .accessible(false),
        );
    }
    number
}

fn unix_time() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

pub fn code_clock() -> Signal<u64> {
    let clock = signal(unix_time().as_secs());
    spawn(async move {
        loop {
            let now = unix_time();
            clock.set(now.as_secs());
            timer(Duration::from_secs(1) - Duration::from_nanos(now.subsec_nanos().into())).await;
        }
    });
    clock
}

pub fn refresh_bar(
    clock: Signal<u64>,
    period: u32,
    accent: AdaptiveColor,
    track: AdaptiveColor,
) -> View {
    let period = u64::from(period);
    let scale = animated_value(1.);
    let indicator = view()
        .w_full()
        .h_full()
        .bg(accent)
        .origin_left()
        .bind_transform(TransformKind::ScaleX, &scale);
    let previous = stored(None);
    effect(move || {
        let second = clock.get();
        // The host animates the whole cycle. Resync at rollover or if the wall clock jumps.
        if let Some(last) = previous.replace(Some(second))
            && second.checked_sub(last) == Some(1)
            && !second.is_multiple_of(period)
        {
            return;
        }
        let now = unix_time();
        let left = Duration::new(period - now.as_secs() % period, 0)
            - Duration::from_nanos(now.subsec_nanos().into());
        scale.set(left.as_secs_f32() / period as f32);
        scale.timing(0., left.as_secs_f32() * 1000., Easing::Linear);
    });
    view()
        .h(px(2.))
        .flex_shrink_0()
        .bg(track)
        .overflow_hidden()
        .accessible(true)
        .role(AccessibilityRole::Progressbar)
        .label(tr("验证码剩余有效时间", "Time until the code expires"))
        .accessibility_value(move || {
            Some(AccessibilityValue {
                min: Some(0.),
                max: Some(period as f32),
                now: Some((period - clock.get() % period) as f32),
                ..Default::default()
            })
        })
        .pointer_events(PointerEvents::None)
        .child(indicator)
}
