use super::*;
use futures::executor::block_on;

#[test]
fn legacy_ids_select_native_providers() {
    for id in ["claude", "claude-code", "claude-acp"] {
        assert_eq!(Provider::for_stream_json(id), Some(Provider::Claude));
    }
    for id in ["codex", "codex-cli", "codex-acp"] {
        assert!(crate::codex::is_codex(id));
    }
    for id in ["antigravity", "antigravity-acp"] {
        assert_eq!(agents::catalog_id(id), "antigravity-acp");
        assert_eq!(Provider::for_stream_json(id), None);
    }
    assert_eq!(Provider::for_stream_json("gemini-cli"), None);
    assert!(!valid_id("../abc"));
    assert!(!valid_id("--help"));
}

#[test]
fn native_arguments_and_attachments() {
    let options = Settings { model: "default".into(), effort: "high".into(), mode: "plan".into() };
    for (provider, flag) in [(Provider::Claude, "--resume"), (Provider::Antigravity, "--conversation")] {
        let args = provider.args(Some("thread-1"), &options, &["/second root".into()]);
        assert!(args.windows(2).any(|a| a == [flag, "thread-1"]));
        assert!(args.windows(2).any(|a| a == ["--add-dir", "/second root"]));
        assert!(!args.iter().any(|s| s.contains("acp") || s.contains("skip-permissions")));
        let text = schema::ContentBlock::Text(schema::TextContent::new("hello"));
        let link = schema::ContentBlock::ResourceLink(schema::ResourceLink::new("a", "file:///a"));
        let input = provider.input(vec![text, link]).unwrap();
        assert_eq!(input["message"]["content"][1]["text"], "\n\n@/a");
        let image = schema::ContentBlock::Image(schema::ImageContent::new("aGk=", "image/png"));
        assert_eq!(provider.input(vec![image]).is_ok(), provider == Provider::Claude);
    }
}

#[test]
fn claude_control_responses_require_explicit_consent() {
    let request = json!({"request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"tool","input":{"command":"pwd"}}});
    for choice in [Some("accept"), Some("decline"), None] {
        let (tx, mut rx) = mpsc::unbounded();
        let (reply, ()) = block_on(async {
            futures::join!(permission(&tx, &request), async {
                let ClientEvent::Permission(ask) = rx.next().await.unwrap() else { panic!() };
                if let Some(choice) = choice {
                    ask.respond.send(Some(schema::PermissionOptionId::new(choice))).unwrap();
                }
            })
        });
        assert_eq!(reply["response"]["request_id"], "r");
        assert_eq!(reply["response"]["response"]["behavior"], if choice == Some("accept") { "allow" } else { "deny" });
    }
}

#[test]
fn streams_only_emit_each_piece_of_text_once() {
    for provider in [Provider::Claude, Provider::Antigravity] {
        let (events, mut rx) = mpsc::unbounded();
        let mut stream = Stream::new(provider, &events);
        let fixtures = if provider == Provider::Claude {
            vec![
                json!({"type":"stream_event","event":{"delta":{"text":"Hi"}}}),
                json!({"type":"assistant","message":{"content":[{"type":"text","text":"Hi"},{"type":"tool_use","id":"t","name":"Read","input":{}}]}}),
                json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]}}),
                json!({"type":"result","result":"Hi","usage":{"input_tokens":2,"output_tokens":3}}),
            ]
        } else {
            vec![
                json!({"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"Hi"}}),
                json!({"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"DONE","tool_name":"view_file"}}),
                json!({"event":"result","result":{"status":"SUCCESS","response":"Hi","usage":{"input_tokens":2,"output_tokens":3}}}),
            ]
        };
        let result = fixtures.iter().filter_map(|value| stream.receive(value).unwrap()).next().unwrap();
        assert_eq!(result.usage.unwrap().total_tokens, 5);
        let mut updates = vec![];
        while let Ok(ClientEvent::Update(update)) = rx.try_recv() {
            updates.push(serde_json::to_value(update).unwrap()["sessionUpdate"].clone());
        }
        assert_eq!(updates, ["agent_message_chunk", "tool_call", "tool_call_update"]);
    }
}

#[test]
fn failed_turn_is_not_a_successful_empty_reply() {
    let (events, _) = mpsc::unbounded();
    assert!(
        Stream::new(Provider::Antigravity, &events).receive(&json!({"event":"result","result":{"status":"ERROR","error":"authentication required"}})).is_err()
    );
    for (message, code) in [
        ("Please run /login", RpcError::AUTH_REQUIRED),
        ("Model not found", RpcError::RESOURCE_NOT_FOUND),
        ("Out of credits", RpcError::INTERNAL),
    ] {
        let result = Stream::new(Provider::Claude, &events).receive(&json!({"type":"result","is_error":true,"result":message}));
        assert_eq!(result.unwrap_err().code, code);
    }
}

#[cfg(unix)]
#[gpui::test]
fn cli_reuses_a_process_and_resumes_on_setting_change(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("fake");
    std::fs::write(
        &program,
        r#"#!/bin/sh
echo "$@" >> launches
while IFS= read -r line; do
    echo '{"type":"system","session_id":"thread-1"}'
    echo '{"type":"result","result":"ok"}'
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (session, opened, mut events) =
        Session::open(Provider::Claude, program, dir.path().into(), vec![], None, vec![], cx.background_executor.clone()).unwrap();
    assert_eq!(opened.config_options.unwrap().len(), 2);
    for i in 0..3 {
        if i == 2 {
            session.set_mode("plan").unwrap();
        }
        let result = block_on(session.run(json!({"type":"user"}))).unwrap();
        assert_eq!(result.stop_reason, schema::StopReason::EndTurn);
    }
    assert!(matches!(events.try_recv(),Ok(ClientEvent::SessionId(id)) if id=="thread-1"));
    let launches = std::fs::read_to_string(dir.path().join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 2);
    assert!(launches.contains("--resume thread-1"));
    assert!(launches.contains("--permission-mode plan"));
}

#[test]
fn antigravity_model_output_ignores_progress() {
    assert_eq!(model_row("Fetching available models..."), None);
    assert_eq!(model_row("gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)"), Some(("gemini-4-hydrogen-high".into(), "Gemini 4 Hydrogen (High)".into())));
    assert_eq!(model_row("--help\tbad"), None);
}

#[cfg(unix)]
#[gpui::test]
fn antigravity_cancel_drops_process_and_keeps_conversation(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("fake-agy");
    std::fs::write(
        &program,
        r#"#!/bin/sh
read -r input
echo '{"event":"init","conversation_id":"conversation-1"}'
read -r next
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (session, _, mut events) =
        Session::open(Provider::Antigravity, program, dir.path().into(), vec![], None, vec![], cx.background_executor.clone()).unwrap();
    let (tx, rx) = oneshot::channel();
    *session.cancel.lock().unwrap() = Some(tx);
    let (result, ()) = block_on(async {
        futures::join!(session.run_until_cancelled(json!({"event":"user"}), rx), async {
            assert!(matches!(events.next().await, Some(ClientEvent::SessionId(_))));
            session.cancel();
        })
    });
    assert_eq!(result.unwrap().stop_reason, schema::StopReason::Cancelled);
    assert_eq!(session.resume.lock().unwrap().as_deref(), Some("conversation-1"));
    assert!(session.idle.lock().unwrap().is_none());
}

#[test]
fn catalog_exposes_native_model_ids_and_extended_efforts() {
    let catalog = json!({"models":[{"value":"default"},{"value":"opus[1m]","displayName":"Opus 1M"},{"value":"--invalid"}]});
    let models = claude_models(&catalog);
    assert_eq!(models, vec![("opus[1m]".to_owned(), "Opus 1M".to_owned())]);
    let settings = Settings { model: "opus[1m]".into(), effort: "xhigh".into(), mode: "default".into() };
    let options = settings.options(&models, Provider::Claude);
    assert_eq!(options[0]["currentValue"], "opus[1m]");
    assert!(options[1]["options"].as_array().unwrap().iter().any(|o| o["value"] == "xhigh"));
    assert!(!Provider::Claude.args(None, &settings, &[]).contains(&"--permission-mode".to_owned()));
}

#[test]
fn claude_questions_return_updated_input_or_deny_on_cancel() {
    let event = json!({"request_id":"a","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"What?","options":[{"label":"A"},{"label":"B"}]}]}}});
    for accept in [true, false] {
        let (tx, mut rx) = mpsc::unbounded();
        let (reply, ()) = block_on(async {
            futures::join!(permission(&tx, &event), async {
                let ClientEvent::Elicitation(req) = rx.next().await.unwrap() else { panic!() };
                if accept {
                    req.respond.send(json!({"action":"accept","content":{"q0000":"B"}})).unwrap();
                }
            })
        });
        let result = &reply["response"]["response"];
        if accept {
            assert_eq!(result["updatedInput"]["answers"]["What?"], "B");
            assert_eq!(result["updatedInput"]["questions"], event["request"]["input"]["questions"]);
        } else {
            assert_eq!(result["behavior"], "deny");
        }
    }
}

#[test]
fn antigravity_tool_errors_and_claude_commands_reach_transcript() {
    let (tx, mut rx) = mpsc::unbounded();
    let mut claude = Stream::new(Provider::Claude, &tx);
    claude.receive(&json!({"type":"system","subtype":"init","slash_commands":["/review"]})).unwrap();
    claude.receive(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"TodoWrite","id":"todos","input":{"todos":[{"content":"Check","status":"in_progress"}]}}]}})).unwrap();
    let mut agy = Stream::new(Provider::Antigravity, &tx);
    agy.receive(&json!({"event":"step_update","step_update":{"step_type":"tool","state":"DONE","step_index":3,"tool_info":{"name":"run_command","parameters":{"CommandLine":"test"},"error":{"message":"denied"}}}})).unwrap();
    let mut transcript = crate::thread::Transcript::default();
    while let Ok(ClientEvent::Update(update)) = rx.try_recv() {
        transcript.apply(update);
    }
    assert_eq!(transcript.plan[0].content, "Check");
    let crate::thread::Entry::ToolCall(tool) = transcript.entries.last().unwrap() else { panic!() };
    assert_eq!(tool.terminal_output.as_deref(), Some("denied"));
    assert_eq!(tool.raw_input.as_ref().unwrap()["command"], "test");
    assert_eq!(tool.status, crate::thread::ToolStatus::Failed);
}
