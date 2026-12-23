//! The connections to a model service from one request to the next.
use super::*;
use crate::{domain::settings::ProxyMode, inference::TurnProgress};

/// What a service does with a request.
enum Act {
    /// Sends the parts with a pause after each, and leaves the connection open.
    Answer(Vec<String>),
    /// Closes the connection without a word.
    Close,
}

fn whole() -> Act {
    let body = r#"{"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}"#;
    Act::Answer(vec![format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )])
}

/// The end of the transfer comes a moment after the end of the reply.
fn streamed() -> Act {
    let reply = json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]});
    let events = format!("data: {reply}\n\ndata: [DONE]\n\n");
    Act::Answer(vec![
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{events}\r\n",
            events.len()
        ),
        "0\r\n\r\n".into(),
    ])
}

/// A service that takes the connections in turn and on each does what `connections` has for
/// its requests.
fn open_service(connections: Vec<Vec<Act>>) -> (Settings, thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for acts in connections {
            let mut stream = support::accept(&listener);
            for act in acts {
                requests.push(support::read_request(&mut stream));
                let Act::Answer(parts) = act else { break };
                for part in parts {
                    stream.write_all(part.as_bytes()).unwrap();
                    thread::sleep(Duration::from_millis(30));
                }
            }
        }
        requests
    });
    let mut settings = support::served_at(address);
    settings.model = "connection-fixture".into();
    (settings, server)
}

/// One round and the pause its tools take, with how often it was tried again.
async fn round(settings: &Settings, streaming: bool) -> Result<usize, String> {
    let mut again = 0;
    let turn = crate::inference::request_round(
        settings,
        || json!({"messages":[{"role":"user","content":"hi"}],"stream":streaming}),
        |_| {},
        |progress| {
            again += usize::from(matches!(progress, TurnProgress::Retrying { .. }));
        },
    )
    .await?;
    assert_eq!(turn.text, "done");
    tokio::time::sleep(Duration::from_millis(100)).await;
    Ok(again)
}

#[test]
fn the_rounds_of_a_request_share_a_connection() {
    // A second connection would find nobody to take it.
    let (settings, server) = open_service(vec![vec![streamed(), whole(), streamed()]]);
    let again = run_request(async {
        Ok([
            round(&settings, true).await?,
            round(&settings, false).await?,
            round(&settings, true).await?,
        ])
    });
    assert_eq!(server.join().unwrap().len(), 3);
    assert_eq!(again.unwrap(), [0; 3]);
}

#[test]
fn a_connection_the_service_has_closed_costs_no_try() {
    let (settings, server) = open_service(vec![
        vec![whole(), Act::Close],
        vec![whole()],
        // One closed at its first request is no kept one: the service fails.
        vec![Act::Close],
        vec![whole()],
    ]);
    let again = run_request(async {
        Ok([
            round(&settings, false).await?,
            round(&settings, false).await?,
        ])
    });
    assert_eq!(again.unwrap(), [0; 2]);
    assert_eq!(run_request(round(&settings, false)).unwrap(), 1);
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[1], requests[2]);
}

#[test]
fn a_changed_proxy_is_used_from_the_next_round_on() {
    let (first, one) = open_service(vec![vec![whole()]]);
    let (second, two) = open_service(vec![vec![whole()]]);
    let through = |proxy: &Settings| {
        let mut settings = first.clone();
        settings.base_url = "http://model.example/v1".into();
        settings.network.mode = ProxyMode::Custom;
        settings.network.proxy_url = proxy.base_url.trim_end_matches("/v1").to_owned();
        settings
    };
    run_request(async {
        round(&through(&first), false).await?;
        round(&through(&second), false).await
    })
    .unwrap();
    for proxy in [one, two] {
        let requests = proxy.join().unwrap();
        assert!(requests[0].starts_with("POST http://model.example/v1/chat/completions "));
    }
}
