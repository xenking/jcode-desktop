use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, Role,
    TestAppContext, Window, div, px,
};

use super::{
    Button, ContextMenu, ContextMenuEntry, IconButton, Pill, PillVariant, ToggleButtonGroup,
    ToggleSegment, Tooltip,
};

/// Renders one pill with a click counter and an optional focus handle.
struct Harness {
    clicks: Rc<Cell<usize>>,
    focus: FocusHandle,
    disabled: bool,
}

impl Harness {
    fn new(cx: &mut Context<Self>, disabled: bool) -> (Self, Rc<Cell<usize>>) {
        let clicks = Rc::new(Cell::new(0));
        let harness = Self {
            clicks: clicks.clone(),
            focus: cx.focus_handle(),
            disabled,
        };
        (harness, clicks)
    }
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div().size(px(400.)).child(
            Pill::primary("pill", "Save")
                .debug_selector("pill")
                .track_focus(&self.focus)
                .disabled(self.disabled)
                .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
        )
    }
}

fn harness(cx: &mut TestAppContext, disabled: bool) -> (gpui::VisualTestContext, Rc<Cell<usize>>) {
    let mut clicks = None;
    let (view, vcx) = cx.add_window_view(|_, cx| {
        let (harness, shared) = Harness::new(cx, disabled);
        clicks = Some(shared);
        harness
    });
    let mut vcx = vcx.clone();
    let handle = view.read_with(&vcx, |harness, _| harness.focus.clone());
    vcx.update(|window, cx| handle.focus(window, cx));
    (vcx, clicks.unwrap())
}

/// A full key press. GPUI fires a keyboard click on key-up, after a key-down
/// on the same focused element.
fn press(vcx: &mut gpui::VisualTestContext, key: &'static str) {
    let keystroke = Keystroke::parse(key).unwrap();
    vcx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(KeyUpEvent { keystroke });
}

#[test]
fn a_pill_is_a_button_named_by_its_label() {
    let pill = Pill::secondary("p", "Open").on_click(|_, _, _| {});
    let semantics = pill.semantics();
    assert_eq!(semantics.role, Role::Button);
    assert_eq!(semantics.label.as_ref(), "Open");
    assert!(semantics.actionable && semantics.focusable);
}

#[test]
fn an_explicit_aria_label_replaces_the_visible_label() {
    let semantics = Pill::compact("p", "×").aria_label("Close tab").semantics();
    assert_eq!(semantics.label.as_ref(), "Close tab");
}

#[test]
fn an_icon_button_is_named_by_its_aria_label() {
    let semantics = Pill::unlabeled(PillVariant::Ghost, "p", "Search").semantics();
    assert_eq!(semantics.role, Role::Button);
    assert_eq!(semantics.label.as_ref(), "Search");
}

#[test]
fn a_disabled_pill_is_neither_actionable_nor_focusable() {
    let semantics = Pill::primary("p", "Save")
        .disabled(true)
        .on_click(|_, _, _| {})
        .semantics();
    assert!(!semantics.actionable);
    assert!(!semantics.focusable);
    assert_eq!(semantics.label.as_ref(), "Save", "still announced");
}

#[test]
fn a_pill_without_a_handler_is_not_actionable() {
    assert!(!Pill::ghost("p", "Info").semantics().actionable);
}

#[test]
fn every_variant_is_a_button() {
    for variant in [
        PillVariant::Primary,
        PillVariant::Secondary,
        PillVariant::Danger,
        PillVariant::Compact,
        PillVariant::Ghost,
    ] {
        assert_eq!(Pill::new(variant, "p", "x").semantics().role, Role::Button);
    }
}

#[gpui::test]
fn clicking_runs_the_handler(cx: &mut TestAppContext) {
    let (mut vcx, clicks) = harness(cx, false);
    let bounds = vcx.debug_bounds("pill").expect("pill is laid out");
    vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
    assert_eq!(clicks.get(), 1);
}

#[gpui::test]
fn enter_and_space_activate_the_focused_pill(cx: &mut TestAppContext) {
    let (mut vcx, clicks) = harness(cx, false);
    press(&mut vcx, "enter");
    assert_eq!(clicks.get(), 1, "Enter activates");
    press(&mut vcx, "space");
    assert_eq!(clicks.get(), 2, "Space activates");
}

#[gpui::test]
fn a_disabled_pill_ignores_clicks_and_keys(cx: &mut TestAppContext) {
    let (mut vcx, clicks) = harness(cx, true);
    let bounds = vcx.debug_bounds("pill").expect("pill is laid out");
    vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
    press(&mut vcx, "enter");
    press(&mut vcx, "space");
    assert_eq!(clicks.get(), 0);
}

/// Lays a tooltip out at its natural width, as a hover layer does.
struct Holder(Entity<Tooltip>);

impl Render for Holder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().child(self.0.clone())
    }
}

fn holder(cx: &mut TestAppContext, tooltip: Tooltip) -> gpui::VisualTestContext {
    let (_, vcx) = cx.add_window_view(|_, cx| Holder(cx.new(|_| tooltip)));
    vcx.clone()
}

#[gpui::test]
fn a_text_tooltip_is_one_laid_out_block(cx: &mut TestAppContext) {
    let mut vcx = holder(cx, Tooltip::text("Rename").debug_selector("tt"));
    assert!(vcx.debug_bounds("tt").is_some());
}

#[gpui::test]
fn a_key_hint_makes_the_tooltip_wider(cx: &mut TestAppContext) {
    let mut plain = holder(cx, Tooltip::text("Rename").debug_selector("tt"));
    let plain_width = plain.debug_bounds("tt").unwrap().size.width;
    let mut hinted = holder(
        cx,
        Tooltip::text("Rename").key_hint("F2").debug_selector("tt"),
    );
    assert!(hinted.debug_bounds("tt").unwrap().size.width > plain_width);
}

#[gpui::test]
fn a_rows_tooltip_lays_out_a_title_and_each_row(cx: &mut TestAppContext) {
    let mut vcx = holder(
        cx,
        Tooltip::rows("Build", ["Version: 1", "Commit: abc"]).debug_selector("tt"),
    );
    for selector in ["tt", "tt-title", "tt-row-0", "tt-row-1"] {
        assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(vcx.debug_bounds("tt-row-2").is_none());
}

#[gpui::test]
fn the_builder_makes_a_view_per_hover(cx: &mut TestAppContext) {
    let (_, vcx) = cx.add_window_view(|_, _| Tooltip::text("root"));
    vcx.update(|window, cx| {
        let build = Tooltip::text("hello").key_hint("F2").builder();
        let _first = build(window, cx);
        let _second = build(window, cx);
    });
}

#[test]
fn button_accessible_label_falls_back_to_visible_label() {
    let btn = Button::new("b", "Submit");
    assert_eq!(btn.accessible_label().as_ref(), "Submit");
    let explicit = Button::new("b", "×").aria_label("Close");
    assert_eq!(explicit.accessible_label().as_ref(), "Close");
}

struct ButtonFocusHarness {
    button_clicks: Rc<Cell<usize>>,
    icon_clicks: Rc<Cell<usize>>,
    explicit_clicks: Rc<Cell<usize>>,
    disabled_clicks: Rc<Cell<usize>>,
    explicit_focus: FocusHandle,
}

impl ButtonFocusHarness {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            button_clicks: Rc::new(Cell::new(0)),
            icon_clicks: Rc::new(Cell::new(0)),
            explicit_clicks: Rc::new(Cell::new(0)),
            disabled_clicks: Rc::new(Cell::new(0)),
            explicit_focus: cx.focus_handle(),
        }
    }
}

impl Render for ButtonFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let button_clicks = self.button_clicks.clone();
        let icon_clicks = self.icon_clicks.clone();
        let explicit_clicks = self.explicit_clicks.clone();
        let disabled_clicks = self.disabled_clicks.clone();
        div()
            .size(px(400.))
            .child(
                Button::new("default-btn", "Run")
                    .debug_selector("default-btn")
                    .on_click(move |_, _, _| button_clicks.set(button_clicks.get() + 1)),
            )
            .child(
                IconButton::new("icon-btn", "Refresh")
                    .on_click(move |_, _, _| icon_clicks.set(icon_clicks.get() + 1)),
            )
            .child(
                Button::new("explicit-btn", "Save")
                    .debug_selector("explicit-btn")
                    .track_focus(&self.explicit_focus)
                    .on_click(move |_, _, _| explicit_clicks.set(explicit_clicks.get() + 1)),
            )
            .child(
                Button::new("disabled-btn", "Disabled")
                    .debug_selector("disabled-btn")
                    .disabled(true)
                    .on_click(move |_, _, _| disabled_clicks.set(disabled_clicks.get() + 1)),
            )
    }
}

#[gpui::test]
fn button_and_icon_button_are_tab_focusable_and_keyboard_activatable(cx: &mut TestAppContext) {
    let (view, vcx) = cx.add_window_view(|_, cx| ButtonFocusHarness::new(cx));
    let mut vcx = vcx.clone();
    let _ = vcx.refresh();

    // Tab 1: default Button without explicit FocusHandle.
    vcx.update(|window, cx| window.focus_next(cx));
    press(&mut vcx, "enter");
    press(&mut vcx, "space");
    assert_eq!(
        view.read_with(&vcx, |h, _| h.button_clicks.get()),
        2,
        "default Button receives tab focus and activates on Enter/Space"
    );

    // Tab 2: IconButton without explicit FocusHandle.
    vcx.update(|window, cx| window.focus_next(cx));
    press(&mut vcx, "enter");
    assert_eq!(
        view.read_with(&vcx, |h, _| h.icon_clicks.get()),
        1,
        "IconButton receives tab focus and activates on Enter"
    );

    // Tab 3: Button with explicit FocusHandle keeps tab stop semantics.
    vcx.update(|window, cx| window.focus_next(cx));
    let explicit_handle = view.read_with(&vcx, |h, _| h.explicit_focus.clone());
    assert!(vcx.update(|window, _| explicit_handle.is_focused(window)));
    press(&mut vcx, "space");
    assert_eq!(
        view.read_with(&vcx, |h, _| h.explicit_clicks.get()),
        1,
        "Button with explicit FocusHandle receives tab focus and activates on Space"
    );

    // Tab 4 wraps back to default Button, skipping the disabled Button.
    vcx.update(|window, cx| window.focus_next(cx));
    press(&mut vcx, "enter");
    assert_eq!(view.read_with(&vcx, |h, _| h.disabled_clicks.get()), 0);
    assert_eq!(view.read_with(&vcx, |h, _| h.button_clicks.get()), 3);
}

#[gpui::test]
fn context_menu_navigates_entries_and_activates_on_enter(cx: &mut TestAppContext) {
    let picked = Rc::new(Cell::new(0usize));
    let dismissed = Rc::new(Cell::new(false));
    let p1 = picked.clone();
    let p2 = picked.clone();

    cx.update(super::menu::bind_keys);
    let (menu, vcx) = cx.add_window_view(|_, cx| {
        ContextMenu::new(cx)
            .header("Thinking Effort")
            .entry(ContextMenuEntry::new("Low", move |_, _| p1.set(1)))
            .entry(ContextMenuEntry::new("Disabled", |_, _| {}).disabled(true))
            .separator()
            .entry(
                ContextMenuEntry::new("High", move |_, _| p2.set(2))
                    .detail("(default)")
                    .checked(true),
            )
    });
    let mut vcx = vcx.clone();
    let dismissed_flag = dismissed.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&menu, move |_, _: &gpui::DismissEvent, _| {
            dismissed_flag.set(true);
        })
    });
    let focus = menu.read_with(&vcx, |m, cx| m.focus_handle(cx));
    vcx.update(|window, cx| focus.focus(window, cx));
    let _ = vcx.refresh();

    // First Down skips Header(0) and lands on Low(1).
    press(&mut vcx, "down");
    assert_eq!(menu.read_with(&vcx, |m, _| m.selected_index()), Some(1));

    // Second Down skips Disabled(2) and Separator(3), landing on High(4).
    press(&mut vcx, "down");
    assert_eq!(menu.read_with(&vcx, |m, _| m.selected_index()), Some(4));

    // Enter invokes High and emits DismissEvent.
    press(&mut vcx, "enter");
    assert_eq!(picked.get(), 2);
    assert!(dismissed.get());
}

#[gpui::test]
fn context_menu_escape_emits_dismiss(cx: &mut TestAppContext) {
    let dismissed = Rc::new(Cell::new(false));
    cx.update(super::menu::bind_keys);
    let (menu, vcx) = cx.add_window_view(|_, cx| {
        ContextMenu::new(cx).entry(ContextMenuEntry::new("One", |_, _| {}))
    });
    let mut vcx = vcx.clone();
    let dismissed_flag = dismissed.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&menu, move |_, _: &gpui::DismissEvent, _| {
            dismissed_flag.set(true);
        })
    });
    let focus = menu.read_with(&vcx, |m, cx| m.focus_handle(cx));
    vcx.update(|window, cx| focus.focus(window, cx));
    let _ = vcx.refresh();

    press(&mut vcx, "escape");
    assert!(dismissed.get());
}

/// Two segments that record which one was chosen.
struct ToggleHarness {
    chosen: Rc<Cell<Option<bool>>>,
    clean: bool,
}

impl Render for ToggleHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16"/></svg>"#;
        let segment = |id: &'static str, on: bool| {
            let chosen = self.chosen.clone();
            ToggleSegment::new(id, ICON, id)
                .selected(self.clean == on)
                .on_click(move |_, _, _| chosen.set(Some(on)))
        };
        div().size(px(400.)).child(
            ToggleButtonGroup::new("modes", "Display")
                .debug_selector("modes")
                .h(px(22.))
                .segment(segment("full", false))
                .segment(segment("clean", true)),
        )
    }
}

#[gpui::test]
fn a_toggle_group_lays_out_square_segments_and_reports_the_click(cx: &mut TestAppContext) {
    let chosen = Rc::new(Cell::new(None));
    let (_, vcx) = cx.add_window_view(|_, _| ToggleHarness {
        chosen: chosen.clone(),
        clean: false,
    });
    let mut vcx = vcx.clone();
    vcx.run_until_parked();
    let group = vcx.debug_bounds("modes").unwrap();
    let full = vcx.debug_bounds("full").unwrap();
    let clean = vcx.debug_bounds("clean").unwrap();
    assert_eq!(group.size.height, px(22.));
    let expected = ToggleButtonGroup::new("w", "w")
        .segment(ToggleSegment::new("a", b"", "a"))
        .segment(ToggleSegment::new("b", b"", "b"))
        .width();
    assert_eq!(group.size.width, expected, "width() matches the layout");
    assert!(full.right() <= clean.left(), "segments sit side by side");
    for segment in [full, clean] {
        assert!(segment.left() > group.left() && segment.right() < group.right());
        assert!(segment.top() > group.top() && segment.bottom() < group.bottom());
    }
    vcx.simulate_click(clean.center(), Default::default());
    assert_eq!(chosen.get(), Some(true));
    vcx.simulate_click(full.center(), Default::default());
    assert_eq!(chosen.get(), Some(false));
}
