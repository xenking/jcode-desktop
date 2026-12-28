use super::*;
use gpui::{Modifiers, Render, TestAppContext, VisualTestContext, px};

struct Chat {
    markdown: String,
    selection: Entity<TextSelection>,
    width: f32,
    hidden: bool,
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .h(px(640.))
            .overflow_hidden()
            .text_size(px(14.))
            .when(self.hidden, |d| d.child(div().h(px(1000.))))
            .child(crate::markdown::render(
                &self.markdown,
                0,
                &self.selection,
                window,
                cx,
            ))
    }
}

fn open(
    cx: &mut TestAppContext,
    markdown: String,
    hidden: bool,
) -> (Entity<Chat>, VisualTestContext) {
    let window = cx.add_window(|_, cx| Chat {
        markdown,
        selection: cx.new(TextSelection::new),
        width: 510.,
        hidden,
    });
    let view = window.root(cx).unwrap();
    let vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    (view, vcx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn copy(cx: &mut VisualTestContext, selector: &'static str, expected: &str) {
    click(cx, selector);
    let text = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(text.as_deref(), Some(expected));
}

fn cache_len(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| cx.default_global::<Cache>().entries.len())
}

#[gpui::test]
fn closed_mermaid_fences_use_form_first_and_render_legacy_diagrams(cx: &mut TestAppContext) {
    let (view, mut cx) = open(cx, "```mermaid\ngraph LR; A --> B\n```".into(), false);
    assert!(cx.debug_bounds("md-mermaid-node-0").is_some());
    for (name, source) in [
        (
            "Russian",
            "flowchart LR\n A[\u{41d}\u{430}\u{447}\u{430}\u{43b}\u{43e}] --> B[\u{41a}\u{43e}\u{43d}\u{435}\u{446}]",
        ),
        (
            "subgraph",
            "flowchart TD\n subgraph Group\n A --> B\n end\n B --> C",
        ),
        ("shapes", "flowchart LR\n A[(Database)] --> B((Circle))"),
        ("label arrow", "flowchart LR\n A[\"Start → End\"] --> B"),
        ("sequence", "sequenceDiagram\n Alice->>Bob: Hello"),
        ("state", "stateDiagram-v2\n [*] --> Ready\n Ready --> [*]"),
        ("ER", "erDiagram\n CUSTOMER ||--o{ ORDER : places"),
    ] {
        view.update(&mut cx, |view, cx| {
            view.markdown = format!("```mermaid\n{source}\n```");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("md-mermaid-native").is_some(), "{name}");
        if matches!(
            name,
            "Russian" | "label arrow" | "sequence" | "state" | "ER"
        ) {
            assert!(cx.debug_bounds("md-mermaid-node-0").is_none(), "{name}");
        }
    }
}

#[gpui::test]
fn wait_for_visible_closed_fences_and_preserve_rejected_source(cx: &mut TestAppContext) {
    let source = "graph LR;A-->B";
    let (view, mut cx) = open(cx, format!("~~~mmd\n{source}\n~~~"), true);
    assert_eq!(
        cache_len(&mut cx),
        0,
        "offscreen measurement must not queue Form"
    );
    view.update(&mut cx, |view, cx| {
        view.hidden = false;
        view.markdown.truncate(view.markdown.len() - 3);
        cx.notify();
    });
    cx.run_until_parked();
    copy(&mut cx, "code-copy", source);
    assert_eq!(
        cache_len(&mut cx),
        0,
        "valid-looking unfinished fences still stream as code"
    );
    view.update(&mut cx, |view, cx| {
        view.markdown.push_str("~~~");
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("md-mermaid-node-0").is_some());
    assert_eq!(cache_len(&mut cx), 1);
    for body in [
        "flowchart LR\n%% keep this comment\n  A[unclosed --> B".to_owned(),
        "flowchart LR\n A[\u{41d}\u{430}\u{447}\u{430}\u{43b}\u{43e}] -->".to_owned(),
        format!(
            "graph TD; A\n%%{}",
            " ".repeat(jcode_desktop_model::mermaid::MAX_INPUT)
        ),
    ] {
        view.update(&mut cx, |view, cx| {
            view.markdown = format!("~~~Mermaid\n{body}\n~~~");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("md-mermaid-native").is_none(),
            "{body:.100}"
        );
        copy(&mut cx, "code-copy", &body);
    }
    assert_eq!(cache_len(&mut cx), 3, "oversize input bypasses the cache");
}

#[gpui::test]
fn shared_form_layout_never_shares_a_camera_or_selection(cx: &mut TestAppContext) {
    let source = r#"graph LR; A["x < y & z"] -->|"a > b & c"| B("It's [OK]!")"#;
    let fence = format!("~~~mermaid\n{source}\n~~~");
    let (left, mut a) = open(cx, fence.clone(), false);
    let (_, mut b) = open(cx, fence, false);
    assert_eq!(cache_len(&mut a), 1);
    let initial = a.debug_bounds("md-mermaid-node-0").unwrap();
    assert_eq!(
        b.debug_bounds("md-mermaid-node-0"),
        Some(initial),
        "cache hits repaint immediately"
    );
    click(&mut a, "md-mermaid-node-0");
    copy(&mut a, "md-mermaid-copy", "x < y & z");
    click(&mut a, "md-mermaid-zoom");
    let enlarged = a.debug_bounds("md-mermaid-node-0").unwrap();
    assert!(enlarged.size.width > initial.size.width * 1.95);
    copy(&mut b, "md-mermaid-copy", source);
    assert_eq!(b.debug_bounds("md-mermaid-node-0"), Some(initial));
    left.update(&mut a, |chat, cx| {
        chat.markdown.push_str("\n\nThe reply continues.");
        cx.notify();
    });
    a.run_until_parked();
    assert_eq!(a.debug_bounds("md-mermaid-node-0"), Some(enlarged));
    click(&mut a, "inline-image-fit");
    click(&mut a, "md-mermaid-edge-0");
    copy(&mut a, "md-mermaid-copy", "a > b & c");
    click(&mut a, "md-mermaid-node-1");
    copy(&mut a, "md-mermaid-copy", "It's [OK]!");
    click(&mut a, "md-mermaid-node-1");
    copy(&mut a, "md-mermaid-copy", source);
    assert_eq!(cache_len(&mut a), 1);
}

#[gpui::test]
fn resizing_refits_the_camera_but_preserves_the_selected_object(cx: &mut TestAppContext) {
    let source = "flowchart LR\nA[Start with an idea] --> B[Make a plan] --> C[Build it] --> D[Verify the result] --> E[Ship it]";
    let (view, mut cx) = open(cx, format!("```mermaid\n{source}\n```"), false);
    let before = cx.debug_bounds("inline-image-viewport").unwrap();
    click(&mut cx, "md-mermaid-node-2");
    click(&mut cx, "md-mermaid-zoom");
    assert!(cx.debug_bounds("inline-image-fit").is_some());
    view.update(&mut cx, |chat, cx| {
        chat.width = 240.;
        cx.notify();
    });
    cx.run_until_parked();
    let narrow = cx.debug_bounds("inline-image-viewport").unwrap();
    assert_ne!(before.size, narrow.size);
    assert!(cx.debug_bounds("inline-image-fit").is_none());
    assert_eq!(
        cx.debug_bounds("md-mermaid-native").unwrap().size,
        narrow.size
    );
    copy(&mut cx, "md-mermaid-copy", "Build it");
    assert_eq!(cache_len(&mut cx), 1);

    view.update(&mut cx, |chat, cx| {
        chat.markdown = "```mermaid\ngraph TD; X[New]\n```".into();
        cx.notify();
    });
    cx.run_until_parked();
    copy(&mut cx, "md-mermaid-copy", "graph TD; X[New]");
    assert_eq!(cache_len(&mut cx), 2);
}

#[gpui::test]
fn eviction_skips_abandoned_requests_and_caches_rejections(cx: &mut TestAppContext) {
    let engine = Engine::FormFirst(ThemePreset::NeutralLight);
    let (first, last) = cx.update(|cx| {
        let first = Cache::request("graph TD; A".into(), engine, cx).downgrade();
        for i in 0..CAPACITY {
            Cache::request(format!("not valid {i}").into(), engine, cx);
        }
        let bad = Cache::request("not valid 0".into(), engine, cx);
        (first, bad)
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(first.upgrade().is_none());
        assert!(last.read(cx).0.is_none());
        assert_eq!(Cache::request("not valid 0".into(), engine, cx), last);
        assert_eq!(cx.global::<Cache>().entries.len(), CAPACITY);
    });
}

#[gpui::test]
fn sequence_diagrams_keep_the_native_desktop_renderer(cx: &mut TestAppContext) {
    let (_, mut cx) = open(
        cx,
        "~~~mermaid\n---\ntitle: Greeting\n---\n%% example\nsequenceDiagram\nAlice->>Bob: hello\n~~~".into(),
        false,
    );
    assert!(cx.debug_bounds("md-mermaid-native").is_some());
    assert!(cx.debug_bounds("md-mermaid-zoom").is_none());
    cx.update(|_, cx| {
        assert!(matches!(
            cx.global::<Cache>().entries[0].2.read(cx).0,
            Some(Geometry::Other(_))
        ));
    });
    for source in [
        "graph LR; X[日]",
        "%% header\nflowchart TB\nA -->",
        "---\ntitle: pie\n---\ngraph LR; X-->Y",
        "piechart is not a known header",
        "wrong syntax",
    ] {
        assert!(matches!(Engine::for_source(source), Engine::FormFirst(_)));
    }
    for source in [
        "stateDiagram-v2",
        "treemap",
        "C4",
        "radar-beta",
        "architecture",
    ] {
        assert!(matches!(Engine::for_source(source), Engine::Other(_)));
    }
}

#[test]
fn mermaid_uses_semantic_desktop_palette() {
    let desktop = Theme::global();
    let diagram = mermaid_theme(desktop);
    assert_eq!(diagram.font_family, desktop.FONT_UI);
    assert_eq!(diagram.font_size, 14.0);
    assert_eq!(diagram.text_color, diagram.primary_text_color);
    assert_eq!(diagram.background, diagram.edge_label_background);
    assert_ne!(diagram.text_color, diagram.background);
}

#[test]
fn native_mermaid_subgraph_title_keeps_readable_contrast() {
    fn luminance(hex: &str) -> f32 {
        let rgb = u32::from_str_radix(hex.strip_prefix('#').unwrap(), 16).unwrap();
        let channel = |shift: u32| {
            let value = ((rgb >> shift) & 0xff) as f32 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    for preset in [ThemePreset::NeutralLight, ThemePreset::NeutralDark] {
        let diagram = mermaid_theme(Theme::preview(preset));
        let fill = luminance(&diagram.cluster_background);
        let title = luminance(&diagram.primary_text_color);
        let ratio = (fill.max(title) + 0.05) / (fill.min(title) + 0.05);
        assert_ne!(diagram.cluster_background, diagram.background, "{preset:?}");
        assert!(
            ratio >= 4.5,
            "{preset:?} subgraph title contrast: {ratio:.2}"
        );
    }
}

#[gpui::test]
fn caches_native_scenes_per_palette(cx: &mut TestAppContext) {
    let source: SharedString =
        "graph LR; A[\u{41d}\u{430}\u{447}\u{430}\u{43b}\u{43e}] --> B[\u{41a}\u{43e}\u{43d}\u{435}\u{446}]"
            .into();
    let (light, dark) = cx.update(|cx| {
        let light = Engine::FormFirst(ThemePreset::NeutralLight);
        let first = Cache::request(source.clone(), light, cx);
        let second = Cache::request(source.clone(), light, cx);
        let dark = Cache::request(source, Engine::FormFirst(ThemePreset::NeutralDark), cx);
        assert_eq!(first, second);
        assert_ne!(first, dark);
        (first, dark)
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let Some(Geometry::Other(light)) = &light.read(cx).0 else {
            panic!("expected light scene")
        };
        let Some(Geometry::Other(dark)) = &dark.read(cx).0 else {
            panic!("expected dark scene")
        };
        assert!(light.width() > 0. && light.height() > 0.);
        assert!(!Arc::ptr_eq(light, dark));
    });
}
