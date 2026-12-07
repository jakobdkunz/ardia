use std::time::Duration;

use gpui::{
    Hsla, IntoElement, ParentElement, Styled, TimedTransformation, Transformation, div, svg,
};

use crate::primitives::icons::{Icon, icon};
use crate::scale::px;

pub const BADGE_SIDE: f32 = 24.0;
const RING_RADIUS: f32 = 9.5;
const RING_STROKE: f32 = 2.5;
const ARROW_SIDE: f32 = 10.0;
const SPIN_PERIOD_MS: u64 = 1500;
const UNKNOWN_SIZE_ARC: f32 = 0.25;
const SHOWN_STEPS: f32 = 100.0;

pub fn shown_fraction(fraction: Option<f64>) -> f32 {
    match fraction {
        Some(fraction) => {
            let clamped = (fraction as f32).clamp(0.02, 1.0);
            (clamped * SHOWN_STEPS).round() / SHOWN_STEPS
        }
        None => UNKNOWN_SIZE_ARC,
    }
}

pub fn ring_svg(fraction: f32) -> String {
    let circumference = std::f32::consts::TAU * RING_RADIUS;
    let filled = circumference * fraction.clamp(0.0, 1.0);
    let gap = circumference - filled + 1.0;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#000\" stroke-width=\"{RING_STROKE}\"><circle cx=\"12\" cy=\"12\" r=\"{RING_RADIUS}\" stroke-opacity=\"0.2\"/><circle cx=\"12\" cy=\"12\" r=\"{RING_RADIUS}\" stroke-linecap=\"round\" stroke-dasharray=\"{filled:.2} {gap:.2}\" transform=\"rotate(-90 12 12)\"/></svg>"
    )
}

pub fn download_badge(fraction: Option<f64>, ink: Hsla, disc: Hsla) -> impl IntoElement {
    let ring = ring_svg(shown_fraction(fraction));
    div()
        .relative()
        .flex_none()
        .size(px(BADGE_SIDE))
        .rounded_full()
        .bg(disc)
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .data(ring.as_bytes())
                .absolute()
                .top_0()
                .left_0()
                .size(px(BADGE_SIDE))
                .text_color(ink)
                .with_timed_transformation(
                    TimedTransformation::rotation(
                        Duration::from_millis(SPIN_PERIOD_MS),
                        Transformation::default(),
                    )
                    .with_max_fps(60.0),
                ),
        )
        .child(icon(Icon::ArrowDown, ARROW_SIDE, ink))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_sizes_show_a_quarter_arc() {
        assert_eq!(shown_fraction(None), UNKNOWN_SIZE_ARC);
    }

    #[test]
    fn fractions_are_kept_to_whole_percents_with_a_visible_start() {
        assert_eq!(shown_fraction(Some(0.0)), 0.02);
        assert_eq!(shown_fraction(Some(0.4567)), 0.46);
        assert_eq!(shown_fraction(Some(2.0)), 1.0);
    }

    #[test]
    fn the_ring_draws_its_track_and_its_progress() {
        let svg = ring_svg(0.5);
        assert_eq!(svg.matches("<circle").count(), 2);
        assert!(svg.contains("stroke-linecap=\"round\""));
    }
}
