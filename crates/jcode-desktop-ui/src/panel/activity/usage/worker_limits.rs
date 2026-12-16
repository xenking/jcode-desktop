use super::*;
use jcode_sdk::api::RuntimeCommand;

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::ApiEvent;
    use serde_json::json;

    #[gpui::test]
    fn worker_limits_in_reopened_panels_target_only_the_attached_worker(cx: &mut gpui::TestAppContext) {
        for id in [String::from("bear"), crate::harness::remote_session_id("paired:0123456789abcdef0123456789abcdef", "bear")] {
            let (bridge, commands) = crate::harness::spawn_recording();
            let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new(id.clone(), None, None, bridge, cx));
            let window = vcx.update(|window, _| window.window_handle());
            vcx.simulate_window_resize(window, gpui::size(px(520.), px(800.)));
            let snapshot = |session: &str, limit| ApiEvent::RuntimeCommandResult {
                session_id: session.to_owned(),
                command: RuntimeCommand::WorkerBudget,
                data: json!({"budget":{"tool_calls":{"used":850,"limit":limit},"requests":{"used":12,"limit":null},"runtime_secs":{"used":70,"limit":300}}}),
                message: String::new(),
            };
            panel.update(vcx, |p, cx| p.apply(&snapshot("other", 850), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("worker-limits").is_none());
            panel.update(vcx, |p, cx| p.apply(&snapshot(&id, 850), cx));
            vcx.run_until_parked();
            let trigger = vcx.debug_bounds("worker-limits").expect("exhausted worker needs a control");
            vcx.simulate_click(trigger.center(), Default::default());
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-requests").is_none());
            let plus = vcx.debug_bounds("extend-tools").expect("extend exhausted calls");
            vcx.simulate_click(plus.center(), Default::default());
            vcx.run_until_parked();
            vcx.simulate_click(plus.center(), Default::default());
            vcx.run_until_parked();
            let extensions: Vec<_> = commands.try_iter().filter_map(|cmd| match cmd {
                Command::RuntimeCommand {session_id, command: RuntimeCommand::WorkerBudget, args} if !args.is_empty() => Some((session_id,args)),
                _ => None,
            }).collect();
            assert_eq!(extensions, [(id.clone(), vec!["extend".to_owned(),"tool_calls=150".to_owned()])]);
            panel.update(vcx, |p, cx| p.apply(&snapshot(&id, 1000), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-tools").is_some());
            vcx.simulate_keystrokes("escape");
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-tools").is_none());
        }
    }
}
