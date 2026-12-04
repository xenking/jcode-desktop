use super::*;

pub(super) fn render(
    cx: &RenderCx,
    path: &str,
    node: &Node,
    window: &mut Window,
    app: &mut App,
) -> AnyElement {
    let NodeKind::Select {
        bind,
        options,
        on_change,
    } = &node.kind
    else {
        unreachable!("select renderer requires a select node");
    };
    let field = node.field.as_deref();
    let mode = field.map_or(FieldMode::Default, |field| field.mode);
    let current = cx.document.state.get(bind);
    let single = current.and_then(Value::as_str);
    let selected = current
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let control_id =
        |part: &str| ElementId::Name(format!("{}:select:{path}:{part}", cx.scope).into());
    let dropdown = (mode == FieldMode::Dropdown)
        .then(|| window.use_keyed_state(control_id("open"), app, |_, _| false));
    let open = dropdown.as_ref().is_some_and(|open| *open.read(app));
    let list = div().id(control_id("options")).flex().gap_1().min_w_0();
    let mut list = if dropdown.is_some() {
        list.flex_col().max_h(px(180.)).overflow_y_scroll()
    } else {
        list.flex_row().flex_wrap()
    };
    for (index, option) in options.iter().enumerate() {
        let value = Value::String(option.value.clone());
        let active = if mode == FieldMode::Multiple {
            selected.contains(&value)
        } else {
            single == Some(&option.value)
        };
        let next = if mode == FieldMode::Multiple {
            let mut selected = selected.clone();
            if active {
                selected.retain(|entry| entry != &value);
            } else {
                selected.push(value);
            }
            Value::Array(selected)
        } else if active && field.is_some_and(|field| !field.required) {
            Value::Null
        } else {
            value
        };
        let emit = cx.emit.clone();
        let key = bind.clone();
        let then = on_change.clone();
        let close = dropdown.clone();
        list = list.child(
            segment(
                control_id(&index.to_string()),
                &option.label,
                active,
                move |_, window, app| {
                    if let Some(close) = &close {
                        close.update(app, |open, _| *open = false);
                        window.refresh();
                    }
                    emit(
                        ViewEvent::SetState {
                            key: key.clone(),
                            value: next.clone(),
                            then: then.clone(),
                        },
                        app,
                    );
                },
            )
            .debug_selector(format!("applet-field-{bind}-option-{index}")),
        );
    }
    let Some(dropdown) = dropdown else {
        return list.into_any_element();
    };
    let label = options
        .iter()
        .find(|option| single == Some(&option.value))
        .map_or("Choose an option", |option| option.label.as_str());
    div()
        .flex()
        .flex_col()
        .gap_1()
        .items_start()
        .min_w_0()
        .child(
            Pill::secondary(control_id("trigger"), label.to_owned())
                .debug_selector(format!("applet-field-{bind}"))
                .glyph(if open { "▴" } else { "▾" })
                .on_click(move |_, window, app| {
                    app.stop_propagation();
                    dropdown.update(app, |open, _| *open = !*open);
                    window.refresh();
                }),
        )
        .when(open, |el| el.child(list))
        .into_any_element()
}
