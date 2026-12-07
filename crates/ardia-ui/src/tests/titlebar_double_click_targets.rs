use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, PageUpdate};
use gpui::accesskit::Action as A11yAction;
use gpui::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext,
    VisualTestContext, point, px,
};

use super::support::{Browser, CLICK_REACH};
use crate::host_data::ExtensionItem;

const EXTENSIONS: [&str; 3] = ["Alpha", "Bravo", "Charlie"];
const EDGE: f32 = 1.0;

struct Layout {
    name: &'static str,
    settings: &'static [(&'static str, &'static str)],
    compact: bool,
    bars: &'static [&'static str],
    page_below: &'static str,
}

const LAYOUTS: &[Layout] = &[
    Layout {
        name: "toolbar",
        settings: &[],
        compact: false,
        bars: &["toolbar", "sidebar-header"],
        page_below: "toolbar",
    },
    Layout {
        name: "compact toolbar",
        settings: &[],
        compact: true,
        bars: &["toolbar", "sidebar-header"],
        page_below: "toolbar",
    },
    Layout {
        name: "address in the sidebar",
        settings: &[("addressBar", "sidebar")],
        compact: false,
        bars: &["sidebar-header", "arc-address", "sidebar-field-extensions"],
        page_below: "content-card",
    },
    Layout {
        name: "horizontal tabs",
        settings: &[("tabLayout", "top")],
        compact: false,
        bars: &["tab-strip", "toolbar"],
        page_below: "toolbar",
    },
];

#[derive(Clone, Debug)]
struct Target {
    label: String,
    bounds: Bounds<Pixels>,
}

fn extension(index: usize) -> ExtensionItem {
    ExtensionItem {
        id: format!("ext-{}", (b'a' + index as u8) as char),
        name: EXTENSIONS[index].into(),
        enabled: true,
        pinned: true,
        pinned_index: Some(index as u32),
        has_action: true,
        action_enabled: true,
        ..ExtensionItem::default()
    }
}

fn open(cx: &mut TestAppContext, layout: &Layout) -> Browser {
    let browser = Browser::open_with(cx, |host| {
        host.set_extensions((0..EXTENSIONS.len()).map(extension).collect());
    });
    let mut patch = SettingsPatch::new()
        .set("addressBarButtons", "always")
        .set("compactToolbar", layout.compact);
    for (key, value) in layout.settings {
        patch = patch.set(key, *value);
    }
    browser.act(
        cx,
        Action::UpdateSettings {
            patch,
            from_sync: false,
        },
    );
    let tab = browser.new_tab(cx, "https://example.com/article");
    browser.act(
        cx,
        Action::UpdatePage {
            tab,
            update: PageUpdate {
                can_go_back: Some(true),
                can_go_forward: Some(true),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
    browser
}

fn bar(
    browser: &Browser,
    cx: &mut TestAppContext,
    layout: &Layout,
    selector: &'static str,
) -> Bounds<Pixels> {
    browser
        .bounds(cx, selector)
        .unwrap_or_else(|| panic!("{}: {selector} is on screen", layout.name))
}

fn pressable_inside(
    browser: &Browser,
    cx: &mut TestAppContext,
    area: Bounds<Pixels>,
) -> Vec<Target> {
    browser
        .handle
        .update(cx, |_, window, _| window.activate_a11y_for_tests())
        .expect("the window is open");
    browser.redraw(cx);
    browser.redraw(cx);
    let (tree, scale) = browser
        .handle
        .update(cx, |_, window, _| {
            (window.a11y_tree_for_tests(), window.scale_factor())
        })
        .expect("the window is open");
    let tree = tree.expect("an accessibility tree once assistive technology is active");
    tree.nodes
        .iter()
        .filter(|(_, node)| node.supports_action(A11yAction::Click) && !node.is_disabled())
        .filter_map(|(_, node)| {
            let rect = node.bounds()?;
            let bounds = Bounds::from_corners(
                point(px(rect.x0 as f32 / scale), px(rect.y0 as f32 / scale)),
                point(px(rect.x1 as f32 / scale), px(rect.y1 as f32 / scale)),
            );
            let inside = bounds.size.width > px(2.0 * EDGE)
                && bounds.size.height > px(2.0 * EDGE)
                && area.contains(&bounds.center())
                && area.contains(&point(bounds.center().x, bounds.origin.y + px(EDGE)));
            inside.then(|| Target {
                label: node.label().unwrap_or_default().to_owned(),
                bounds,
            })
        })
        .collect()
}

fn double_click_zooms(browser: &Browser, cx: &mut TestAppContext, at: Point<Pixels>) -> usize {
    cx.executor().advance_clock(CLICK_REACH);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let before = visual.titlebar_double_clicks();
    for click_count in [1, 2] {
        visual.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        visual.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
        visual.run_until_parked();
    }
    visual.titlebar_double_clicks() - before
}

fn probes(target: &Target) -> [(&'static str, Point<Pixels>); 2] {
    let center = target.bounds.center();
    [
        (
            "top edge",
            point(center.x, target.bounds.origin.y + px(EDGE)),
        ),
        ("centre", center),
    ]
}

#[gpui::test]
fn double_clicking_any_top_bar_control_high_or_centred_never_zooms(cx: &mut TestAppContext) {
    for layout in LAYOUTS {
        let browser = open(cx, layout);
        let mut targets = Vec::new();
        assert!(
            browser.bounds(cx, layout.bars[0]).is_some(),
            "{}: {} is on screen",
            layout.name,
            layout.bars[0]
        );
        for selector in layout.bars {
            if let Some(area) = browser.bounds(cx, selector) {
                targets.extend(pressable_inside(&browser, cx, area));
            }
        }
        let labels: Vec<&str> = targets.iter().map(|t| t.label.as_str()).collect();
        for expected in EXTENSIONS {
            assert!(
                labels.contains(&expected),
                "{}: extension {expected} is swept, found {labels:?}",
                layout.name
            );
        }
        assert!(
            targets.len() > EXTENSIONS.len() + 2,
            "{}: the sweep reaches the bar's controls, found {labels:?}",
            layout.name
        );
        for target in &targets {
            for (spot, at) in probes(target) {
                let fresh = open(cx, layout);
                assert_eq!(
                    double_click_zooms(&fresh, cx, at),
                    0,
                    "{}: double-clicking the {spot} of {:?} at {at:?} must not zoom the window",
                    layout.name,
                    target.label
                );
            }
        }
    }
}

#[gpui::test]
fn double_clicking_the_top_of_the_page_never_zooms(cx: &mut TestAppContext) {
    for layout in LAYOUTS {
        let browser = open(cx, layout);
        let above = bar(&browser, cx, layout, layout.page_below);
        let card = bar(&browser, cx, layout, "content-card");
        let top = if layout.page_below == "content-card" {
            above.origin.y
        } else {
            above.bottom()
        };
        for inset in [EDGE, 4.0, 12.0] {
            for x in [
                card.origin.x + px(24.0),
                card.center().x,
                card.right() - px(24.0),
            ] {
                let at = point(x, top + px(inset));
                assert!(card.contains(&at), "{}: {at:?} is on the page", layout.name);
                assert_eq!(
                    double_click_zooms(&browser, cx, at),
                    0,
                    "{}: double-clicking the page {inset}px below its top at {at:?} must not zoom",
                    layout.name
                );
            }
        }
    }
}

#[gpui::test]
fn double_clicking_the_empty_top_bar_band_still_zooms_once(cx: &mut TestAppContext) {
    for layout in LAYOUTS
        .iter()
        .filter(|layout| layout.page_below == "toolbar")
    {
        let browser = open(cx, layout);
        let toolbar = bar(&browser, cx, layout, "toolbar");
        let field = browser
            .bounds(cx, "url-field")
            .unwrap_or_else(|| panic!("{}: url-field is on screen", layout.name));
        assert!(
            field.origin.y > toolbar.origin.y + px(EDGE),
            "{}: the band above the address field is empty toolbar",
            layout.name
        );
        let at = point(field.center().x, toolbar.origin.y + px(EDGE));
        assert_eq!(
            double_click_zooms(&browser, cx, at),
            1,
            "{}: the empty band above the controls is still the titlebar",
            layout.name
        );
    }
}

#[test]
fn only_the_second_of_two_back_to_back_band_presses_zooms() {
    use crate::sidebar::header::{TitlebarGesture, TitlebarPress, titlebar_gesture};
    let press = |serial, clicks| TitlebarPress { serial, clicks };
    assert_eq!(titlebar_gesture(None, press(7, 1)), TitlebarGesture::Drag);
    assert_eq!(
        titlebar_gesture(Some(press(6, 1)), press(7, 2)),
        TitlebarGesture::Zoom
    );
    assert_eq!(
        titlebar_gesture(None, press(7, 2)),
        TitlebarGesture::Drag,
        "a second click whose first click hit a control is a fresh press on the band"
    );
    assert_eq!(
        titlebar_gesture(Some(press(5, 1)), press(7, 2)),
        TitlebarGesture::Drag,
        "another press came between the two band presses"
    );
    assert_eq!(
        titlebar_gesture(Some(press(6, 2)), press(7, 3)),
        TitlebarGesture::Rest,
        "a triple click zooms once and never toggles back"
    );
    assert_eq!(
        titlebar_gesture(Some(press(u64::MAX, 1)), press(0, 2)),
        TitlebarGesture::Zoom
    );
}
