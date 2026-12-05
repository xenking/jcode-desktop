use super::*;

#[derive(Clone, Copy)]
pub(super) enum Field {
    Todos,
    Tokens,
    Account,
    Effort,
    Cache,
    Model,
    Provider,
    Activity,
}

impl Field {
    const DROP_ORDER: [Self; 6] = [
        Self::Todos,
        Self::Tokens,
        Self::Account,
        Self::Effort,
        Self::Cache,
        Self::Model,
    ];
    const ALL: [Self; 8] = [
        Self::Todos,
        Self::Tokens,
        Self::Account,
        Self::Effort,
        Self::Cache,
        Self::Model,
        Self::Provider,
        Self::Activity,
    ];

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    fn width(self) -> f32 {
        match self {
            Self::Todos => 36.0,
            Self::Tokens => 24.0,
            Self::Account => 12.0,
            Self::Effort | Self::Provider => 10.0,
            Self::Cache => 28.0,
            Self::Model => 52.0,
            Self::Activity => 24.0,
        }
    }
}

pub(super) const GAP: f32 = 1.5;
// Row margins (8 + 8), left padding and border (8 + 1), right padding (gutter + 8).
const ROW_INSET: f32 = 33.0 + crate::scrollbar::GUTTER;
const CHECKOUT_INDENT: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fields(u8);

impl Fields {
    pub(super) fn present(fields: [(Field, bool); 8]) -> Self {
        Self(
            fields
                .into_iter()
                .filter(|(_, present)| *present)
                .fold(0, |mask, (field, _)| mask | field.bit()),
        )
    }

    pub(super) fn contains(self, field: Field) -> bool {
        self.0 & field.bit() != 0
    }

    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn width(self) -> f32 {
        Field::ALL
            .into_iter()
            .filter(|field| self.contains(*field))
            .map(Field::width)
            .sum::<f32>()
            + GAP * self.0.count_ones().saturating_sub(1) as f32
    }
}

fn visible_fields(mut fields: Fields, available: f32) -> Fields {
    for field in Field::DROP_ORDER {
        if fields.width() <= available {
            break;
        }
        fields.0 &= !field.bit();
    }
    fields
}

#[derive(Clone, Copy)]
pub(super) struct Fit([[Fields; 256]; 2]);

impl Fit {
    fn new(width: f32) -> Self {
        Self([ROW_INSET, ROW_INSET + CHECKOUT_INDENT].map(|inset| {
            std::array::from_fn(|mask| visible_fields(Fields(mask as u8), width - inset))
        }))
    }

    pub(super) fn visible(&self, fields: Fields, checkout: bool) -> Fields {
        self.0[usize::from(checkout)][usize::from(fields.0)]
    }
}

#[derive(Default)]
pub(super) struct FitCache {
    fit: Option<(f32, Fit)>,
    #[cfg(test)]
    rebuilds: usize,
}

impl FitCache {
    pub(super) fn at_width(&mut self, width: f32) -> Fit {
        if let Some((cached_width, fit)) = self.fit
            && cached_width == width
        {
            return fit;
        }
        let fit = Fit::new(width);
        self.fit = Some((width, fit));
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        fit
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Route {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub effort: Option<String>,
    pub account: Option<String>,
}

impl Route {
    pub(super) fn for_panel(panel: &Panel, cx: &App) -> Self {
        Self {
            model: panel.model.clone(),
            provider: panel.provider.clone(),
            effort: panel.reasoning_effort.clone(),
            account: panel.sidebar_account_icon(cx),
        }
    }

    pub(super) fn with_catalog(
        mut self,
        info: &jcode_sdk::SessionInfo,
        meta: Option<&jcode_sdk::WorkerMeta>,
    ) -> Self {
        let source = info.context.as_ref();
        self.model = self
            .model
            .or_else(|| meta.and_then(|m| m.model.clone()))
            .or_else(|| source.and_then(|c| c.model.clone()));
        self.provider = self
            .provider
            .or_else(|| meta.and_then(|m| m.provider.clone()));
        self.effort = self
            .effort
            .or_else(|| meta.and_then(|m| m.effort.clone()))
            .or_else(|| source.and_then(|c| c.reasoning_effort.clone()));
        self
    }
}

pub(super) fn route(
    prefix: &str,
    position: &str,
    provider: Option<gpui::AnyElement>,
    model: Option<String>,
    effort: Option<gpui::AnyElement>,
) -> gpui::Div {
    let effort_selector = format!("{prefix}-effort-{position}");
    let route_selector = format!("{prefix}-route-{position}");
    let model_selector = format!("{prefix}-model-{position}");
    div()
        .debug_selector(move || route_selector.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_size(px(9.5))
        .text_color(Theme::global().TEXT_FAINT)
        .children(provider)
        .children(model.map(|model| {
            div()
                .debug_selector(move || model_selector.clone())
                .when(prefix == "sidebar", |el| {
                    el.max_w(px(Field::Model.width())).truncate()
                })
                .child(model)
        }))
        .children(effort.map(|effort| {
            div()
                .debug_selector(move || effort_selector.clone())
                .flex_none()
                .child(effort)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_metadata_drops_in_order_and_keeps_activity_and_provider() {
        let mut fit = FitCache::default();
        let all = Fields(u8::MAX);
        let mut expected = all;
        for drop in Field::DROP_ORDER {
            let width = expected.width() + ROW_INSET;
            assert_eq!(fit.at_width(width).visible(all, false), expected);
            expected.0 &= !drop.bit();
            assert_eq!(fit.at_width(width - 0.5).visible(all, false), expected);
        }
        assert_eq!(fit.at_width(0.0).visible(all, true), expected);
        assert!(expected.contains(Field::Provider));
        assert!(expected.contains(Field::Activity));
    }

    #[test]
    fn sidebar_metadata_rebuilds_only_on_resize_not_for_new_fields_or_checkout_rows() {
        let mut fit = FitCache::default();
        for _frame in 0..10 {
            for bits in [64, 192, 255] {
                for checkout in [false, true] {
                    fit.at_width(224.0).visible(Fields(bits), checkout);
                }
            }
        }
        assert_eq!(fit.rebuilds, 1);
        fit.at_width(180.0);
        assert_eq!(fit.rebuilds, 2);
    }
}
