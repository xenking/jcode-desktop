//! Native display math rendered as SVG.
use super::*;

#[derive(Clone)]
pub(super) struct RenderedMath {
    pub(super) svg: Arc<[u8]>,
    pub(super) width: f32,
    pub(super) height: f32,
}

pub(super) const MATH_CACHE_CAPACITY: usize = 128;
pub(super) static MATH_CACHE: LazyLock<Mutex<VecDeque<(u64, RenderedMath)>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

/// Typeset display math natively and embed the glyph outlines in a crisp SVG.
pub(super) fn render_math_svg(source: &str) -> Result<RenderedMath, String> {
    let key = hash(source);
    if let Ok(mut cache) = MATH_CACHE.lock()
        && let Some(index) = cache.iter().position(|(cached_key, _)| *cached_key == key)
    {
        let entry = cache.remove(index).expect("cached math entry exists");
        let rendered = entry.1.clone();
        cache.push_back(entry);
        return Ok(rendered);
    }

    let source = source.to_owned();
    let rendered = std::panic::catch_unwind(move || {
        let ast = ratex_parser::parse(&source).map_err(|error| error.to_string())?;
        let layout = ratex_layout::layout(&ast, &ratex_layout::LayoutOptions::default());
        let display_list = ratex_layout::to_display_list(&layout);
        let font_size = 20.0;
        let padding = 3.0;
        let options = ratex_svg::SvgOptions {
            font_size,
            padding,
            stroke_width: 1.0,
            embed_glyphs: true,
            font_dir: String::new(),
        };
        let width = (display_list.width * font_size + padding * 2.0) as f32;
        let height =
            ((display_list.height + display_list.depth) * font_size + padding * 2.0) as f32;
        let svg = ratex_svg::render_to_svg(&display_list, &options)
            .replace("rgba(0,0,0,1)", "currentColor");
        Ok::<_, String>(RenderedMath {
            svg: Arc::from(svg.into_bytes()),
            width: width.max(1.0),
            height: height.max(1.0),
        })
    })
    .map_err(|_| "math renderer panicked".to_string())??;

    if let Ok(mut cache) = MATH_CACHE.lock() {
        cache.push_back((key, rendered.clone()));
        while cache.len() > MATH_CACHE_CAPACITY {
            cache.pop_front();
        }
    }
    Ok(rendered)
}

pub(super) fn math_block(
    source: &str,
    selection: &gpui::Entity<TextSelection>,
    key: SharedString,
    window: &gpui::Window,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let shell = div()
        .debug_selector(|| "md-math".into())
        .w_full()
        .my_2()
        .text_color(Theme::global().TEXT);

    match render_math_svg(source) {
        Ok(rendered) => shell
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .child(
                gpui::svg()
                    .data(rendered.svg.as_ref())
                    .w(px(rendered.width))
                    .h(px(rendered.height))
                    .max_w_full()
                    .text_color(Theme::global().TEXT),
            )
            .into_any_element(),
        Err(_) => shell
            .text_center()
            .text_size(px(16.0))
            .child(text_selection::plain(
                selection.clone(),
                key,
                latex_to_text(source),
                window,
                cx,
            ))
            .into_any_element(),
    }
}

#[derive(Clone, Default)]
pub(crate) struct MediaPreviewHandler {
    pub(crate) fit_scroll: Option<crate::inline_image::FitScroll>,
    pub(crate) on_gesture: Option<crate::inline_image::GestureHandler>,
}
