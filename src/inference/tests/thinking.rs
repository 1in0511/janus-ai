use super::*;
use crate::domain::{Chat, execution::StepStatus};
use crate::inference::decoder::response_text;

#[test]
fn chat_reasoning_aliases_are_displayed_without_entering_the_reply() {
    for key in ["reasoning_content", "reasoning", "thinking"] {
        for streaming in [false, true] {
            let mut decoder = Decoder::default();
            let mut reasoning = json!({key:"先检查输入，再计算。"});
            let answer = if streaming {
                let source = format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":reasoning}]}),
                    json!({"choices":[{"delta":{"content":"结果为 42。"},"finish_reason":"stop"}]})
                );
                let mut answer = String::new();
                for byte in source.bytes() {
                    answer.extend(decoder.feed(&[byte]).unwrap());
                }
                answer
            } else {
                reasoning["content"] = json!("结果为 42。");
                let response = json!({"choices":[{"message":reasoning}]});
                let response = decoder.convert_complete(response).unwrap();
                decoder.capture_complete(&response);
                response_text(&response)
            };
            assert_eq!(answer, "结果为 42。");
            let turn = decoder.into_turn(answer);
            assert_eq!(turn.thinking, "先检查输入，再计算。");
            assert_eq!(
                turn.reasoning_content.as_deref(),
                (key == "reasoning_content").then_some("先检查输入，再计算。")
            );
        }
    }
}

#[test]
fn responses_reasoning_parts_are_ordered_and_final_snapshots_do_not_duplicate_them() {
    let response = json!({"status":"completed","output":[
        {"type":"reasoning","id":"rs-1","encrypted_content":"opaque-reasoning","summary":[
            {"type":"summary_text","text":"先检查文件。"},
            {"type":"summary_text","text":"再运行测试。"}
        ]},
        {"type":"reasoning","id":"rs-2","content":[{"type":"reasoning_text","text":"确认结果。"}]},
        {"type":"message","role":"assistant","content":[{"type":"output_text","text":"已完成。"}]}
    ]});
    for streaming in [false, true] {
        let mut decoder = Decoder::new(crate::inference::Api::Responses);
        let answer = if streaming {
            let events = [
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":1,"delta":"再运行测试。"}),
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"先检查"}),
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"文件。"}),
                json!({"type":"response.reasoning_summary_text.done","output_index":0,"summary_index":0,"text":"先检查文件。"}),
                json!({"type":"response.reasoning_summary_part.done","output_index":0,"summary_index":1,"part":{"type":"summary_text","text":"再运行测试。"}}),
                json!({"type":"response.output_item.done","output_index":0,"item":response["output"][0]}),
                json!({"type":"response.reasoning_text.delta","output_index":1,"content_index":0,"delta":"确认结果。"}),
                json!({"type":"response.reasoning_text.done","output_index":1,"content_index":0,"text":"确认结果。"}),
                json!({"type":"response.output_text.delta","output_index":2,"delta":"已完成。"}),
                json!({"type":"response.completed","response":response}),
            ];
            let source: String = events
                .iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect();
            let mut answer = String::new();
            for byte in source.bytes() {
                answer.extend(decoder.feed(&[byte]).unwrap());
            }
            answer
        } else {
            let response = decoder.convert_complete(response.clone()).unwrap();
            decoder.capture_complete(&response);
            response_text(&response)
        };
        assert_eq!(answer, "已完成。");
        let turn = decoder.into_turn(answer);
        assert_eq!(turn.thinking, "先检查文件。\n\n再运行测试。\n\n确认结果。");
        assert!(turn.reasoning_content.is_none());
        assert_eq!(
            if streaming {
                &turn.output[0]["janus_provider_output"]["0"]["encrypted_content"]
            } else {
                &turn.output[0]["janus_provider_output"][0]["encrypted_content"]
            },
            "opaque-reasoning"
        );
        assert!(!turn.thinking.contains("opaque-reasoning"));
    }
    let mut opaque = response;
    opaque["output"].as_array_mut().unwrap().remove(1);
    opaque["output"][0]
        .as_object_mut()
        .unwrap()
        .remove("summary");
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    let opaque = decoder.convert_complete(opaque).unwrap();
    decoder.capture_complete(&opaque);
    let text = response_text(&opaque);
    assert!(decoder.into_turn(text).thinking.is_empty());
}

#[test]
fn streamed_thinking_settles_before_reply_finishes_and_survives_stop() {
    for (responses, after_answer, explicit_done) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (true, true, true),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (resume, resumed) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            let value = if responses {
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"先验证边界条件。"})
            } else {
                json!({"choices":[{"delta":{"reasoning_content":"先验证边界条件。"}}]})
            };
            let mut source = format!("data: {value}\n\n");
            if responses {
                let done = json!({"type":"response.reasoning_summary_text.done","output_index":0,"summary_index":0,"text":"先验证边界条件。"});
                source.push_str(&format!("data: {done}\n\n"));
            }
            if explicit_done {
                let done = json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs-1","summary":[{"type":"summary_text","text":"先验证边界条件。"}]}});
                source.push_str(&format!("data: {done}\n\n"));
            }
            if after_answer {
                let answer = if responses {
                    json!({"type":"response.output_text.delta","output_index":1,"delta":"部分回复"})
                } else {
                    json!({"choices":[{"delta":{"content":"部分回复"}}]})
                };
                source.push_str(&format!("data: {answer}\n\n"));
            }
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{source}").unwrap();
            stream.flush().unwrap();
            resumed.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                base_url: format!("http://{address}/v1"),
                model: if responses {
                    "codex-thinking-stop"
                } else {
                    "deepseek-thinking-stop"
                }
                .into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut chat = Chat::new(1);
        let messages = chat.begin("检查输入".into());
        chat.start_trace(1);
        let (sender, receiver) = mpsc::channel();
        let cancel = spawn_chat(
            settings,
            messages,
            None,
            1,
            1,
            Arc::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        loop {
            match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Step { step, .. } => {
                    chat.apply_step(1, step);
                    let step = &chat.traces[0].steps[0];
                    let received = step.thinking == "先验证边界条件。"
                        && (!(after_answer || explicit_done)
                            || step.thinking_finished_at.is_some())
                        && (!after_answer || chat.messages.last().unwrap().content == "部分回复");
                    if received {
                        break;
                    }
                }
                Event::Finished { error, .. } => panic!("finished before stop: {error:?}"),
                Event::Delta { text, .. } => {
                    assert!(after_answer);
                    chat.append_answer(&text);
                }
                _ => {}
            }
        }
        let expected_answer = if after_answer { "部分回复" } else { "" };
        assert_eq!(chat.messages.last().unwrap().content, expected_answer);
        assert_eq!(chat.traces[0].steps[0].status, StepStatus::Running);
        assert_eq!(
            chat.traces[0].steps[0].thinking_active(),
            !(after_answer || explicit_done)
        );
        let thought_finished = chat.traces[0].steps[0].thinking_finished_at;
        cancel.send(()).unwrap();
        loop {
            if let Event::Finished { error, .. } =
                receiver.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                assert!(error.is_none(), "{error:?}");
                chat.finish(error);
                break;
            }
        }
        let saved = serde_json::to_string(&chat).unwrap();
        let restored: Chat = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.traces[0].steps[0].thinking, "先验证边界条件。");
        assert_eq!(restored.traces[0].steps[0].status, StepStatus::Stopped);
        assert_eq!(restored.messages.last().unwrap().content, expected_answer);
        if after_answer || explicit_done {
            assert_eq!(
                restored.traces[0].steps[0].thinking_finished_at,
                thought_finished
            );
        }
        resume.send(()).unwrap();
        server.join().unwrap();
    }
}

#[test]
fn late_reasoning_snapshots_preserve_the_finished_phase_and_next_round_starts_fresh() {
    use crate::{agent::Reporter, inference::TurnProgress};

    for initial_thinking in [false, true] {
        let mut steps = Vec::new();
        let mut reporter = Reporter::new(|step| step.record(&mut steps));
        reporter.model_started(1);
        if initial_thinking {
            reporter.progress(TurnProgress::Reasoning(
                crate::domain::execution::TextUpdate {
                    offset: 0,
                    text: "先验证输入。".into(),
                },
            ));
        }
        reporter.progress(TurnProgress::Receiving);
        reporter.progress(TurnProgress::Reasoning(
            crate::domain::execution::TextUpdate {
                offset: 0,
                text: "先验证输入。补齐思考摘要。".into(),
            },
        ));
        reporter.progress(TurnProgress::ReasoningFinished);
        reporter.model_started(2);
        reporter.progress(TurnProgress::Reasoning(
            crate::domain::execution::TextUpdate {
                offset: 0,
                text: "下一轮思考。".into(),
            },
        ));
        drop(reporter);

        let receiving = steps
            .iter()
            .position(|step| step.detail == "模型已响应，正在生成")
            .unwrap();
        let finished_at = steps[receiving].thinking_finished_at;
        assert!(finished_at.is_some());
        for step in steps[receiving..]
            .iter()
            .filter(|step| step.id == "model:1")
        {
            assert_eq!(step.status, StepStatus::Running);
            assert!(!step.thinking_active());
            assert_eq!(step.thinking_finished_at, finished_at);
            assert_eq!(step.detail, "模型已响应，正在生成");
        }
        let next_round = steps.last().unwrap();
        assert_eq!(next_round.thinking, "下一轮思考。");
        assert!(next_round.thinking_active());
    }
}

#[test]
fn thinking_written_at_the_start_of_the_reply_is_shown_as_thinking() {
    let content = "<think>\n先检查输入。\n</think>\n\n结果为 42。";
    for streaming in [false, true] {
        let mut decoder = Decoder::default();
        let answer = if streaming {
            let (head, tail) = content.split_at(5);
            let source = format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{"content":head}}]}),
                json!({"choices":[{"delta":{"content":tail},"finish_reason":"stop"}]})
            );
            let mut answer = String::new();
            for byte in source.bytes() {
                answer.extend(decoder.feed(&[byte]).unwrap());
            }
            assert!(decoder.reasoning_finished);
            answer
        } else {
            // An empty reasoning field, as some services send, takes nothing away.
            let message = json!({"content":content,"reasoning_content":""});
            let response = json!({"choices":[{"message":message,"finish_reason":"stop"}]});
            let response = decoder.convert_complete(response).unwrap();
            decoder.capture_complete(&response);
            decoder.split_complete(response_text(&response))
        };
        assert_eq!(answer, "结果为 42。");
        let turn = decoder.into_turn(answer);
        assert_eq!(turn.thinking.trim(), "先检查输入。");
        // It is not sent back as the service's own reasoning field, but kept to go back
        // inside the reply, as it came.
        assert_eq!(turn.reasoning_content.unwrap_or_default(), "");
        let kept = json!({"janus_inline_thinking":"先检查输入。"});
        assert!(turn.output.contains(&kept), "{:?}", turn.output);
    }
}

#[test]
fn inline_thinking_goes_back_only_to_the_model_that_wrote_it() {
    use crate::domain::transcript::{RecordedTurn, Replay};
    let settings = support::codec_settings(crate::inference::Api::Chat);
    let round = |origin: String| {
        let mut message = Message::text(Role::Assistant, "");
        message.replay = Some(Replay {
            turn: RecordedTurn {
                origin: Some(origin),
                text: "Done.".into(),
                calls: Vec::new(),
                output: vec![json!({"janus_inline_thinking":"Check first."})],
                reasoning: None,
                note: None,
            },
            results: Vec::new(),
        });
        message
    };
    let same = crate::inference::protocol::origin(&settings);
    let body = crate::inference::request_body(&settings, &[round(same)]);
    assert_eq!(
        body["messages"][0]["content"],
        "<think>\nCheck first.\n</think>\n\nDone."
    );
    let body = crate::inference::request_body(&settings, &[round("another model".into())]);
    assert_eq!(body["messages"][0]["content"], "Done.");
}

#[test]
fn a_reply_that_only_closes_its_thinking_is_split_when_it_ends() {
    let mut decoder = Decoder::default();
    let source = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"content":"先想一想。\n</think>\n\n答案。"},"finish_reason":"stop"}]})
    );
    let answer: String = decoder.feed(source.as_bytes()).unwrap().concat();
    // While it streams nothing tells it apart from the reply.
    assert!(answer.starts_with("先想一想。"));
    let turn = decoder.into_turn(answer);
    assert_eq!(turn.text, "答案。");
    assert_eq!(turn.thinking, "先想一想。");
    assert!(
        turn.output
            .contains(&json!({"janus_inline_thinking":"先想一想。"}))
    );
}

#[test]
fn a_closing_tag_is_the_model_s_text_after_thinking_that_came_otherwise() {
    let reply = |delta: serde_json::Value| {
        let mut decoder = Decoder::default();
        let source = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":delta,"finish_reason":"stop"}]})
        );
        let answer: String = decoder.feed(source.as_bytes()).unwrap().concat();
        decoder.into_turn(answer)
    };
    // The service sent the thinking apart.
    let turn =
        reply(json!({"reasoning_content":"想过了。","content":"A tag:\n</think>\nends it."}));
    assert_eq!(turn.text, "A tag:\n</think>\nends it.");
    assert_eq!(turn.thinking, "想过了。");
    // The reply opened the tag itself, even with nothing inside.
    let turn = reply(json!({"content":"<think></think>A tag:\n</think>\nends it."}));
    assert_eq!(turn.text, "A tag:\n</think>\nends it.");
    assert!(turn.thinking.is_empty());
}
