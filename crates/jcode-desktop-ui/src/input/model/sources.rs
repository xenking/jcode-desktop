//! The two-pane model picker: a Sources column (providers and accounts) beside
//! the model list. Picking a source narrows the list to that group and pins
//! its quota header above it; Tab moves the keyboard between the columns.
use super::*;
use crate::components::{Button, ButtonStyle, Divider, IconButton, KeybindingBadge, Popover};
use model_menu::{SourceFilter, SourceItem};
use std::cell::RefCell;
use std::rc::Rc;

/// Width of the Sources column.
const SOURCES_WIDTH: f32 = 210.0;
/// Narrowest model column the picker keeps beside the Sources column.
const MODELS_MIN_WIDTH: f32 = 340.0;
/// Widest the two-pane picker grows, however wide the composer is.
pub(super) const PICKER_MAX_WIDTH: f32 = 760.0;
/// Height of one source row.
const SOURCE_ROW: f32 = 28.0;
/// Width kept for a row's quota hint (`100%` at 11px), drawn or not, so the
/// account name never re-truncates when a hint comes or goes.
const SOURCE_HINT_WIDTH: f32 = 30.0;
const SOURCE_LIST_INSET: f32 = 4.0;
const SOURCE_ROW_INSET: f32 = 8.0;
const SOURCE_ROW_GAP: f32 = 8.0;
const SOURCE_LOGO_WIDTH: f32 = 14.0;
const SOURCE_ACCOUNT_WIDTH: f32 = 16.0;

/// Source rows derived from the catalog, kept until the catalog, the serving
/// route or the Sources filter changes. Rendering reads them every frame.
struct SourcesCache {
    revision: u64,
    query: String,
    items: Rc<[SourceItem]>,
}

/// Keyboard and filter state of the Sources column. Lives as long as the
/// picker's input, which the composer recreates each time the picker opens.
#[derive(Default)]
pub(super) struct SourcePane {
    filter: SourceFilter,
    query: String,
    /// The keyboard drives the Sources column instead of the model list.
    focused: bool,
    selection: usize,
    collapsed: bool,
    scroll: gpui::ScrollHandle,
    cache: RefCell<Option<SourcesCache>>,
}

impl SourcePane {
    /// The group key the model list is narrowed to, if any.
    pub(super) fn group(&self) -> Option<&str> {
        match &self.filter {
            SourceFilter::All | SourceFilter::Favorites => None,
            SourceFilter::Group(key) => Some(key),
        }
    }

    pub(super) fn favorites(&self) -> bool {
        self.filter == SourceFilter::Favorites
    }

    #[cfg(test)]
    pub(super) fn query_for_test(&self) -> &str {
        &self.query
    }

    #[cfg(test)]
    pub(super) fn focused_for_test(&self) -> bool {
        self.focused
    }
}

impl PromptInput {
    /// The model picker on its model step shows the Sources column beside
    /// the list. The inline `/model` menu and the effort and manage steps keep
    /// the single list.
    pub(super) fn model_two_pane(&self) -> bool {
        self.picker_prefix == Some("/model") && self.model_stage == model_stage::ModelStage::Models
    }

    /// Whether the Sources column is showing: not collapsed, and the picker
    /// is wide enough to keep a usable model column beside it.
    fn sources_open(&self) -> bool {
        let wide = self.composer_bounds.get().is_none_or(|bounds| {
            bounds.size.width.min(px(PICKER_MAX_WIDTH)) >= px(SOURCES_WIDTH + MODELS_MIN_WIDTH)
        });
        self.model_two_pane() && !self.model_sources.collapsed && wide
    }

    /// The Sources column has the keyboard, so typed and pasted text
    /// filters sources instead of editing the model query.
    pub(super) fn sources_keyboard(&self) -> bool {
        self.sources_open() && self.model_sources.focused
    }

    /// Returns keyboard focus from the Sources column to the Models column.
    pub(super) fn focus_models_pane(&mut self, cx: &mut Context<Self>) {
        if self.model_sources.focused {
            self.model_sources.focused = false;
            cx.notify();
        }
    }

    /// Sources over the routes the picker lists, filtered by the Sources
    /// column's own query. Ranking and grouping the catalog is not free, so
    /// the rows are rebuilt only when `suggestions_revision` (catalog, serving
    /// route, hidden models) or the query moves, not on every frame.
    pub(super) fn model_source_items(&self) -> Rc<[SourceItem]> {
        let revision = self.suggestions_revision;
        let query = &self.model_sources.query;
        if let Some(cached) = self.model_sources.cache.borrow().as_ref()
            && cached.revision == revision
            && &cached.query == query
        {
            return cached.items.clone();
        }
        let items: Rc<[SourceItem]> = self.build_model_source_items().into();
        *self.model_sources.cache.borrow_mut() = Some(SourcesCache {
            revision,
            query: query.clone(),
            items: items.clone(),
        });
        items
    }

    #[cfg(test)]
    pub(crate) fn model_source_labels_for_test(&self) -> Vec<String> {
        self.model_source_items()
            .iter()
            .filter(|item| !item.provider.is_empty())
            .map(|item| item.label.clone())
            .collect()
    }

    fn build_model_source_items(&self) -> Vec<SourceItem> {
        let current = self.current_route();
        let hidden: Vec<String> = crate::config::hidden_models()
            .into_iter()
            .filter(|hidden| Some(hidden.as_str()) != current)
            .collect();
        let models = model_stage::visible_models(&self.command_models, &hidden);
        let serving = self
            .current_model_spec()
            .or_else(|| self.current_model.clone());
        let mut items = model_menu::sources_for_models(
            &models,
            &self.model_details,
            serving.as_deref(),
            self.current_account.as_deref(),
            &self.model_sources.query,
        );
        let query = self.model_sources.query.trim().to_ascii_lowercase();
        if "favorites".contains(&query) {
            let favorites = crate::config::favorite_models();
            items.insert(
                0,
                SourceItem {
                    filter: SourceFilter::Favorites,
                    label: "Favorites".into(),
                    provider: String::new(),
                    logo: None,
                    account_icon: None,
                    sample_spec: None,
                    active: false,
                    model_count: models
                        .iter()
                        .filter(|model| favorites.contains(model))
                        .count(),
                },
            );
        }
        items
    }

    /// Tab: move the keyboard to the other column. False when the picker has
    /// no Sources column, so Tab keeps its usual meaning.
    pub(super) fn toggle_source_focus(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sources_open() {
            return false;
        }
        let focused = !self.model_sources.focused;
        self.model_sources.focused = focused;
        if focused {
            let filter = &self.model_sources.filter;
            self.model_sources.selection = self
                .model_source_items()
                .iter()
                .position(|item| &item.filter == filter)
                .unwrap_or(0);
            self.model_sources
                .scroll
                .scroll_to_item(self.model_sources.selection);
        }
        cx.notify();
        true
    }

    /// Up/Down while the Sources column has the keyboard.
    pub(super) fn step_source_selection(&mut self, direction: i8, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        let len = self.model_source_items().len();
        if len > 0 {
            let next =
                crate::choice_keys::step(self.model_sources.selection, isize::from(direction), len);
            self.model_sources.selection = next;
            self.model_sources.scroll.scroll_to_item(next);
            cx.notify();
        }
        true
    }

    /// Enter while the Sources column has the keyboard: narrow the list to
    /// the highlighted source and hand the keyboard back to the models.
    pub(super) fn accept_source_row(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        let chosen = self
            .model_source_items()
            .get(self.model_sources.selection)
            .map(|item| item.filter.clone());
        if let Some(filter) = chosen {
            self.choose_source(filter, cx);
        }
        self.model_sources.focused = false;
        cx.notify();
        true
    }

    /// Typing while the Sources column has the keyboard filters sources, not
    /// models. An empty `text` deletes the last character.
    pub(super) fn type_into_sources(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        if text.is_empty() {
            self.model_sources.query.pop();
        } else {
            self.model_sources
                .query
                .extend(text.chars().filter(|c| !c.is_control()));
        }
        self.model_sources.selection = 0;
        self.model_sources.scroll.scroll_to_item(0);
        cx.notify();
        true
    }

    /// Word deletion while the Sources column has the keyboard trims the
    /// Sources filter, never the model query.
    pub(super) fn delete_word_back_in_sources(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        let query = &mut self.model_sources.query;
        query.truncate(previous_word_boundary(query, query.len()));
        self.model_sources.selection = 0;
        self.model_sources.scroll.scroll_to_item(0);
        cx.notify();
        true
    }

    /// Kill-to-start while the Sources column has the keyboard empties the
    /// Sources filter.
    pub(super) fn clear_sources_query(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        self.model_sources.query.clear();
        self.model_sources.selection = 0;
        self.model_sources.scroll.scroll_to_item(0);
        cx.notify();
        true
    }

    /// The Sources filter is a single line edited at its end. Forward
    /// deletion and cut have nothing to act on there, and must not fall
    /// through to the model query behind it.
    pub(super) fn sources_swallow_edit(&self) -> bool {
        self.sources_keyboard()
    }

    /// Pasting while the Sources column has the keyboard filters sources,
    /// like typing. Unlike typing, empty text pastes nothing rather than
    /// deleting a character.
    pub(super) fn paste_into_sources(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.sources_keyboard() {
            return false;
        }
        if !text.is_empty() {
            self.type_into_sources(text, cx);
        }
        true
    }

    fn choose_source(&mut self, filter: SourceFilter, cx: &mut Context<Self>) {
        if self.model_sources.filter != filter {
            self.model_sources.filter = filter;
            self.suggestions_revision += 1;
            self.command_selection = 0;
            self.command_selection_explicit = None;
            self.reveal_command(0);
        }
        cx.notify();
    }

    fn set_sources_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.model_sources.collapsed = collapsed;
        if collapsed {
            self.model_sources.focused = false;
        }
        cx.notify();
    }

    /// The picker body: Sources column, divider, and the model column with
    /// its search field, the chosen source's pinned quota header, the list
    /// and a footer.
    pub(super) fn render_model_panes(
        &self,
        search_field: Option<impl IntoElement>,
        list: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let sources_open = self.sources_open();
        let items = if sources_open || self.model_sources.group().is_some() {
            self.model_source_items()
        } else {
            Rc::from([])
        };
        let pinned = self.render_pinned_source(&items, cx);
        let models = div()
            .debug_selector(|| "model-picker-models-pane".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(search_field.map(|field| {
                div()
                    .flex()
                    .items_center()
                    .when(!self.model_sources.focused, |field| {
                        field.bg(Theme::global().wash(crate::theme::Ink::Text, 0.03))
                    })
                    .child(div().flex_1().min_w_0().child(field))
            }))
            .child(Divider::horizontal())
            .children(pinned)
            .child(div().flex_1().min_h_0().child(list))
            .child(Divider::horizontal())
            .child(self.render_models_footer(sources_open, cx));
        let body = Popover::new()
            .w_full()
            .max_h_full()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .min_h_0()
                    .when(sources_open, |row| {
                        row.child(self.render_sources_column(&items, cx))
                            .child(Divider::vertical().full())
                    })
                    .child(models),
            );
        div()
            .debug_selector(|| "model-picker-two-pane".into())
            .w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .child(body)
            .into_any_element()
    }

    /// The left column: source filter, source rows and a collapse button.
    fn render_sources_column(&self, items: &[SourceItem], cx: &mut Context<Self>) -> gpui::Div {
        let theme = Theme::global();
        let focused = self.model_sources.focused;
        let query = self.model_sources.query.clone();
        let field = div()
            .id("model-source-filter")
            .debug_selector(|| "model-source-filter".into())
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .when(focused, |field| {
                field.bg(theme.wash(crate::theme::Ink::Text, 0.03))
            })
            .text_size(px(13.0))
            .font_family(theme.FONT_UI)
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if query.is_empty() {
                        theme.TEXT_FAINT
                    } else {
                        theme.TEXT
                    })
                    .child(if query.is_empty() {
                        "Select a source...".to_owned()
                    } else {
                        query
                    }),
            )
            .child(KeybindingBadge::new("tab"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus_handle, cx);
                    if !this.model_sources.focused {
                        this.toggle_source_focus(cx);
                    }
                }),
            );
        let show_used = jcode_base::config::config().display.usage_display_used();
        let rows: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let hint = item
                    .sample_spec
                    .as_deref()
                    .and_then(|spec| self.route_quota(spec, cx))
                    .and_then(|quota| quota.compact_percent(show_used));
                self.render_source_row(index, item, hint, cx)
            })
            .collect();
        let entity = cx.entity().downgrade();
        div()
            .debug_selector(|| "model-picker-sources-pane".into())
            .w(px(SOURCES_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .child(field)
            .child(Divider::horizontal())
            .child(
                div()
                    .id("model-source-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.model_sources.scroll)
                    .p(px(SOURCE_LIST_INSET))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(rows)
                    .when(items.is_empty(), |list| {
                        list.child(
                            div()
                                .px_2()
                                .py_1p5()
                                .text_size(px(12.0))
                                .text_color(theme.TEXT_FAINT)
                                .child("No sources match"),
                        )
                    })
                    .children(self.render_held_accounts(cx)),
            )
            .child(Divider::horizontal())
            .child(
                div().flex().items_center().px_1().py_1().child(
                    IconButton::new("model-sources-collapse", "Hide sources")
                        .icon(
                            include_bytes!("../../../../../assets/icons/arrow-left.svg"),
                            12.0,
                        )
                        .on_click(move |_, _, cx| {
                            let _ =
                                entity.update(cx, |this, cx| this.set_sources_collapsed(true, cx));
                        }),
                ),
            )
    }

    /// Accounts that cannot serve now, with why. Outside the source rows, so
    /// neither the keyboard nor a query can select them.
    fn render_held_accounts(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.held_accounts.is_empty() {
            return None;
        }
        let theme = Theme::global();
        let rows = self.held_accounts.iter().enumerate().map(|(index, hold)| {
            div()
                .debug_selector(move || format!("model-source-held-{index}"))
                .flex()
                .flex_col()
                .px(px(SOURCE_ROW_INSET))
                .py_1()
                .text_size(px(12.0))
                .child(
                    div()
                        .truncate()
                        .text_color(theme.TEXT_DIM)
                        .child(crate::routing::account_name(&hold.account).to_owned()),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(px(11.0))
                        .text_color(theme.TEXT_FAINT)
                        .child(hold.reason.clone()),
                )
                .children(hold.sign_in.then(|| {
                    Button::new(("model-source-sign-in", index), "Sign in again")
                        .debug_selector(format!("model-source-sign-in-{index}"))
                        .button_style(ButtonStyle::Subtle)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(open) = &this.on_open_accounts {
                                open(window, cx);
                            }
                        }))
                }))
        });
        Some(
            div()
                .debug_selector(|| "model-source-held".into())
                .flex()
                .flex_col()
                .pt_2()
                .child(
                    div()
                        .px(px(SOURCE_ROW_INSET))
                        .text_size(px(11.0))
                        .text_color(theme.TEXT_FAINT)
                        .child("Unavailable"),
                )
                .children(rows),
        )
    }

    #[cfg(test)]
    pub(crate) fn held_accounts_for_test(&self) -> &[crate::routing::gate::AccountHold] {
        &self.held_accounts
    }

    fn render_source_row(
        &self,
        index: usize,
        item: &SourceItem,
        hint: Option<(String, f32)>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::global();
        let chosen = item.filter == self.model_sources.filter;
        let highlighted = self.model_sources.focused && index == self.model_sources.selection;
        let ink = if chosen || highlighted {
            theme.TEXT
        } else {
            theme.TEXT_DIM
        };
        let logo_ink = if item.active { theme.ACCENT } else { ink };
        let icon = match item.logo {
            Some(logo) => {
                model_picker::provider_logo(logo, &item.provider, SOURCE_LOGO_WIDTH, logo_ink)
            }
            None if item.filter == SourceFilter::Favorites => div()
                .debug_selector(|| "model-source-favorites-icon".into())
                .w(px(SOURCE_LOGO_WIDTH))
                .flex_none()
                .text_color(ink)
                .child("★")
                .into_any_element(),
            None => gpui::svg()
                .data(include_bytes!("../../../../../assets/icons/list.svg").as_slice())
                .size(px(SOURCE_LOGO_WIDTH))
                .flex_none()
                .text_color(ink)
                .into_any_element(),
        };
        let filter = item.filter.clone();
        // GPUI needs a definite width on every measure pass to lay out the ellipsis.
        let slots = [
            Some(SOURCE_LOGO_WIDTH),
            item.account_icon.as_ref().map(|_| SOURCE_ACCOUNT_WIDTH),
            item.sample_spec.as_ref().map(|_| SOURCE_HINT_WIDTH),
        ];
        let label_width = SOURCES_WIDTH
            - 2.0 * (SOURCE_LIST_INSET + SOURCE_ROW_INSET)
            - slots
                .into_iter()
                .flatten()
                .map(|width| width + SOURCE_ROW_GAP)
                .sum::<f32>();
        div()
            .id(("model-source", index))
            .debug_selector(move || format!("model-source-row-{index}"))
            .when(item.filter == SourceFilter::Favorites, |row| {
                row.relative()
                    .children(crate::fixture_control_targets::marker(
                        || "model-source-favorites".into(),
                        || None,
                    ))
            })
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SOURCE_ROW_GAP))
            .h(px(SOURCE_ROW))
            .px(px(SOURCE_ROW_INSET))
            .rounded_full()
            .when(highlighted, |row| {
                row.bg(theme.wash(crate::theme::Ink::Text, 0.08))
            })
            .when(chosen && !highlighted, |row| {
                row.bg(theme.wash(crate::theme::Ink::Text, 0.05))
            })
            .hover(|row| row.bg(theme.wash(crate::theme::Ink::Text, 0.06)))
            .text_size(px(12.5))
            .font_family(theme.FONT_UI)
            .text_color(ink)
            .cursor_pointer()
            .when(item.sample_spec.is_some(), |row| {
                let (label, provider, active) =
                    (item.label.clone(), item.provider.clone(), item.active);
                row.tooltip(move |_, cx| {
                    let label_includes_provider = label == provider
                        || label
                            .strip_prefix(provider.as_str())
                            .is_some_and(|rest| rest.starts_with(" · "));
                    let mut text = if label_includes_provider {
                        label.clone()
                    } else {
                        format!("{provider} · {label}")
                    };
                    if active {
                        text.push_str(" · Active");
                    }
                    cx.new(|_| crate::components::Tooltip::header_text(text))
                        .into()
                })
            })
            .child(icon)
            .children(item.account_icon.as_ref().map(|icon| {
                div()
                    .debug_selector(move || format!("model-source-account-icon-{index}"))
                    .w(px(SOURCE_ACCOUNT_WIDTH))
                    .flex_none()
                    .text_center()
                    .child(icon.clone())
            }))
            .child(
                div()
                    .debug_selector(move || format!("model-source-label-{index}"))
                    .flex_none()
                    .w(px(label_width))
                    .truncate()
                    .child(item.label.clone()),
            )
            .when(item.sample_spec.is_some(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(px(SOURCE_HINT_WIDTH))
                        .flex()
                        .justify_end()
                        .text_size(px(11.0))
                        .children(hint.map(|(text, used)| {
                            div()
                                .debug_selector(move || format!("model-source-quota-{index}"))
                                .text_color(crate::account_status::usage_color(used, theme))
                                .child(text)
                        })),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus_handle, cx);
                    this.model_sources.selection = index;
                    this.model_sources.focused = false;
                    this.choose_source(filter.clone(), cx);
                }),
            )
    }

    /// The chosen source's group header, quota bars included, pinned above
    /// the model list while the list is narrowed to it.
    fn render_pinned_source(&self, items: &[SourceItem], cx: &App) -> Option<gpui::Div> {
        let key = self.model_sources.group()?;
        let item = items
            .iter()
            .find(|item| matches!(&item.filter, SourceFilter::Group(group) if group == key))?;
        let spec = item.sample_spec.as_deref()?;
        Some(
            div()
                .debug_selector(|| "model-picker-pinned-header".into())
                .flex_none()
                .pb_1()
                .child(self.render_group_header(usize::MAX, item.label.clone(), Some(spec), cx)),
        )
    }

    fn render_models_footer(&self, sources_open: bool, cx: &mut Context<Self>) -> gpui::Div {
        let expand = cx.entity().downgrade();
        let action = cx.entity().downgrade();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .py_1()
            .children((!sources_open && self.model_sources.collapsed).then(|| {
                IconButton::new("model-sources-expand", "Show sources")
                    .icon(
                        include_bytes!("../../../../../assets/icons/sections.svg"),
                        12.0,
                    )
                    .on_click(move |_, _, cx| {
                        let _ = expand.update(cx, |this, cx| this.set_sources_collapsed(false, cx));
                    })
            }))
            .child(div().flex_1())
            .children(self.render_highlighted_pin(cx))
            .child(
                div()
                    .relative()
                    .children(crate::fixture_control_targets::marker(
                        || "model-picker-filter".into(),
                        || None,
                    ))
                    .child(
                        Button::new("model-picker-filter", "Filter model list")
                            .button_style(ButtonStyle::Subtle)
                            .debug_selector("model-picker-filter")
                            .keep_focus()
                            .on_click(move |_, _, cx| {
                                let _ = action.update(cx, |this, cx| {
                                    this.go_to_model_stage(model_stage::ModelStage::Manage, cx);
                                });
                            }),
                    ),
            )
    }
}
