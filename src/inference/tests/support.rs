use super::*;
use crate::inference::Api;

use std::{
    io::{Read, Write},
    net::TcpListener,
};

pub(crate) fn service(
    status: &str,
    body: &str,
    requests: usize,
) -> (Settings, thread::JoinHandle<Vec<String>>) {
    scripted_service(
        (0..requests)
            .map(|_| (status, "application/json", body))
            .collect(),
    )
}

pub(crate) fn scripted_service(
    responses: Vec<(&str, &str, &str)>,
) -> (Settings, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let responses: Vec<_> = responses.into_iter().map(|(status, content_type, body)| format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())).collect();
    let server = thread::spawn(move || {
        let mut received = Vec::new();
        for response in responses {
            let mut stream = accept(&listener);
            received.push(read_request(&mut stream));
            stream.write_all(response.as_bytes()).unwrap();
        }
        received
    });
    (served_at(address), server)
}

/// How a streamed reply begins.
pub(crate) const SSE_HEAD: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

/// A service that answers each connection in turn with one of `replies`: parts sent as
/// they are, each once its pause, in milliseconds, is over.
pub(crate) fn paced_service(
    replies: Vec<Vec<(u64, String)>>,
) -> (Settings, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        for reply in replies {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            for (pause, part) in reply {
                thread::sleep(Duration::from_millis(pause));
                // The client may have given up on this reply.
                if stream.write_all(part.as_bytes()).is_err() {
                    break;
                }
            }
        }
    });
    (served_at(address), server)
}

pub(crate) fn accept(listener: &TcpListener) -> std::net::TcpStream {
    // Interpreted protocol frames and sandboxed tool batches can exceed 5s in debug builds.
    let deadline = Instant::now() + Duration::from_secs(20);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5))
            }
            Err(error) => panic!("fixture server did not receive the expected request: {error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
}

pub(crate) fn served_at(address: std::net::SocketAddr) -> Settings {
    Settings {
        connection: crate::domain::settings::ModelService {
            base_url: format!("http://{address}/v1"),
            api_key: "test-credential".into(),

            ..Default::default()
        },
        ..Default::default()
    }
}

pub(crate) fn read_request(stream: &mut std::net::TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = stream.read(&mut buffer).unwrap();
        assert!(count > 0 && request.len() < 8192);
        request.extend_from_slice(&buffer[..count]);
    }
    let header_end = request
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap()
        + 4;
    let length: usize = std::str::from_utf8(&request[..header_end])
        .unwrap()
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse().unwrap())
        })
        .unwrap_or(0);
    while request.len() < header_end + length {
        let count = stream.read(&mut buffer).unwrap();
        assert!(count > 0 && request.len() < 4 << 20);
        request.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(request).unwrap()
}

pub(crate) fn set_protocol(settings: &mut Settings, api: Api) {
    let protocol = match api {
        Api::Chat => "chat_completions",
        Api::Responses => "responses",
        Api::Anthropic => "anthropic",
        Api::Gemini => "gemini",
        Api::Ollama => "ollama",
        Api::Native => "auto",
    };
    settings.protocol = serde_json::from_value(json!(protocol)).unwrap();
}

pub(crate) fn wire_api(settings: &Settings) -> Api {
    let codec = crate::inference::codec::Codec::new(settings).unwrap();
    let info = codec.describe();
    serde_json::from_value(info["api"].clone()).unwrap()
}

pub(crate) fn codec_settings(api: Api) -> Settings {
    let mut settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: "https://fixture.example/v1".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    set_protocol(&mut settings, api);
    settings
}
/// Assert the native encoder's outbound request body.
pub(crate) fn request_body(settings: &Settings, messages: &[Message], api: Api) -> Value {
    let body = crate::inference::protocol::request_body(settings, messages);
    wire_body(settings, body, api)
}
fn wire_body(settings: &Settings, body: Value, api: Api) -> Value {
    let mut codec = crate::inference::codec::Codec::new(settings).unwrap();
    codec.use_test_api(api);
    codec.request(settings, &body).unwrap().body
}

/// Exercise provider codecs with one archived tool exchange. The receipt is a
/// test fixture; no model-generated command is executed.
pub(crate) async fn archived_exchange(
    settings: &Settings,
    input: &[Message],
    workspace: &crate::workspace::Workspace,
    mut text: impl FnMut(String),
    steps: impl FnMut(crate::domain::execution::StepUpdate),
) -> Result<(), String> {
    use crate::{
        agent::reporter::Reporter,
        domain::transcript::{RecordedCall, RecordedTurn, Replay},
        inference,
    };
    let mut messages = input.to_vec();
    messages.insert(0, Message::text(Role::System, workspace.instructions()));
    let packet = |messages: &[Message]| {
        let mut body = inference::request_body(settings, messages);
        body["tools"] = json!([{"type":"function","function":{"name":"write_file","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}}]);
        body
    };
    let mut reporter = Reporter::new(steps);
    reporter.model_started(1);
    let first = inference::request_turn(
        settings,
        || packet(&messages),
        &mut text,
        |p| reporter.progress(p),
    )
    .await?;
    reporter.model_finished(Ok(&first));
    let [call] = first.calls.as_slice() else {
        return Err("expected one recorded tool call".into());
    };
    let receipt = json!({"path":"native.txt","entries":[],"written_bytes":2}).to_string();
    reporter.tool_started(call);
    reporter.tool_finished(call, &receipt, None);
    let mut archived = Message::text(Role::Assistant, first.text.clone());
    archived.replay = Some(Replay {
        turn: RecordedTurn {
            origin: first.origin,
            text: first.text.clone(),
            output: first.output,
            reasoning: first.reasoning_content,
            calls: vec![RecordedCall {
                index: call.index,
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            }],
            note: None,
        },
        results: vec![receipt],
    });
    messages.push(archived);
    if !first.text.is_empty() {
        text("\n\n".into());
    }
    reporter.model_started(2);
    let last = inference::request_turn(
        settings,
        || packet(&messages),
        text,
        |p| reporter.progress(p),
    )
    .await?;
    reporter.model_finished(Ok(&last));
    Ok(())
}
