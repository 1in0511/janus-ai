use super::*;

fn base() -> Url {
    Url::parse("https://docs.example.com/guide/intro.html").unwrap()
}

#[test]
fn a_page_reads_as_text_with_its_structure_and_without_its_chrome() {
    let html = r#"<!DOCTYPE html><html><head><title>Intro &amp; Setup</title>
        <style>body { color: red }</style><script>alert("x")</script></head>
        <body><nav><a href="/">Home</a> <a href="/api">API</a></nav>
        <h1>Getting   started</h1>
        <p>Install it with <code>cargo</code>, then read the <a href="../api/index.html">API docs</a>.<br>Next line&nbsp;here &#x2014; and &#169; 2026.</p>
        <ul><li>First</li><li>Second <b>bold</b></li></ul>
        <pre><code>fn main() {
    println!("hi");
}</code></pre>
        <!-- a comment <p>hidden</p> -->
        <table><tr><th>Name</th><th>Value</th></tr><tr><td>a</td><td>1</td></tr></table>
        <p>1 < 2 and I <3 it</p>
        <footer>Copyright</footer></body></html>"#;
    let (title, text) = readable(html, &base());
    assert_eq!(title, "Intro & Setup");
    assert_eq!(
        text,
        "# Getting started\n\nInstall it with cargo, then read the [API docs](https://docs.example.com/api/index.html).\nNext line here — and © 2026.\n\n- First\n- Second bold\n\n```\nfn main() {\n    println!(\"hi\");\n}\n```\n\nName | Value |\n\na | 1 |\n\n1 < 2 and I <3 it"
    );
}

#[test]
fn the_main_content_is_preferred_when_it_holds_the_page() {
    let body = "Real content. ".repeat(20);
    let html = format!(
        "<html><body><div class=sidebar>Menu Menu Menu</div><main id=\"m\"><p>{body}</p></main></body></html>"
    );
    let (_, text) = readable(&html, &base());
    assert!(text.starts_with("Real content."), "{text}");
    assert!(!text.contains("Menu"));
    // A main element with little in it is not taken for the page.
    let (_, text) = readable("<body><p>Article text</p><main>tiny</main></body>", &base());
    assert!(text.contains("Article text") && text.contains("tiny"));
    // An unclosed head still lets the body through.
    let (_, text) = readable("<html><head><title>t</title><body><p>Body</p>", &base());
    assert_eq!(text, "Body");
}

#[test]
fn links_and_entities_that_cannot_be_used_stay_as_text() {
    let (_, text) = readable(
        r#"<p><a href="javascript:void(0)">Click</a> <a href='#top'>Top</a> <a>Bare</a> AT&T &bogus; &#xZZ;</p>"#,
        &base(),
    );
    assert_eq!(
        text,
        "Click [Top](https://docs.example.com/guide/intro.html#top) Bare AT&T &bogus; &#xZZ;"
    );
}

/// Serves one response to each request, from a list in order.
fn serve(responses: Vec<(&'static str, &'static str, String)>) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for (status, kind, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}")
}

#[test]
fn pages_are_fetched_read_in_parts_and_refused_when_not_text() {
    let long = format!(
        "<html><body><p>{}</p></body></html>",
        "word ".repeat(10_000)
    );
    let address = serve(vec![
        ("200 OK", "text/html; charset=utf-8", long),
        (
            "200 OK",
            "text/html; charset=utf-8",
            format!(
                "<html><body><p>{}</p></body></html>",
                "word ".repeat(10_000)
            ),
        ),
        ("200 OK", "application/json", r#"{"ok":true}"#.into()),
        ("404 Not Found", "text/plain", "missing page".into()),
        ("200 OK", "image/png", "PNG".into()),
    ]);
    let network = NetworkSettings::default();
    let run = |args: Value| {
        let network = network.clone();
        crate::agent::run_request(async move { fetch(&network, &args).await })
    };
    let first = run(json!({"url": format!("{address}/page")})).unwrap();
    assert_eq!(first["total_chars"], 49_999);
    assert_eq!(first["text"].as_str().unwrap().chars().count(), PAGE_CHARS);
    assert_eq!(first["next_start"], PAGE_CHARS);
    let rest = run(json!({"url": format!("{address}/page"), "start": PAGE_CHARS})).unwrap();
    assert_eq!(rest["text"].as_str().unwrap().chars().count(), 9_999);
    assert!(rest.get("next_start").is_none());
    let data = run(json!({"url": format!("{address}/data.json")})).unwrap();
    assert_eq!(data["text"], r#"{"ok":true}"#);
    let missing = run(json!({"url": format!("{address}/gone")})).unwrap_err();
    assert!(
        missing.contains("404") && missing.contains("missing page"),
        "{missing}"
    );
    let image = run(json!({"url": format!("{address}/a.png")})).unwrap_err();
    assert!(image.contains("image/png"), "{image}");
    for url in ["file:///etc/passwd", "example.com", "ftp://example.com"] {
        assert!(run(json!({"url": url})).is_err(), "{url}");
    }
}

const RESULTS: &str = r#"<div id="links" class="results">
<div class="result results_links result--ad"><h2 class="result__title">
<a rel="nofollow" class="result__a" href="https://duckduckgo.com/y.js?ad_domain=shop.example&amp;u3=x">Buy now</a></h2>
<a class="result__snippet" href="https://duckduckgo.com/y.js?x">An ad</a></div>
<div class="result results_links web-result"><h2 class="result__title">
<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.egui.rs%2F&amp;rut=abc">egui - An immediate mode GUI written in <b>Rust</b></a></h2>
<a class="result__url" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.egui.rs%2F&amp;rut=abc">www.egui.rs</a>
<a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.egui.rs%2F&amp;rut=abc">egui is a simple, fast, and highly portable <b>immediate mode</b> GUI library &amp; more.</a></div>
<div class="result results_links web-result"><h2 class="result__title">
<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Fegui%2Flatest%2Fegui%2F%3Fsearch%3Da%26b&amp;rut=def">egui - Rust</a></h2>
</div>
<div class="result results_links web-result"><h2 class="result__title">
<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.egui.rs%2F&amp;rut=ghi">egui again</a></h2></div>
<div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=javascript%3Aalert(1)">Bad</a></div>
</div>"#;

#[test]
fn search_results_keep_titles_addresses_and_snippets_and_leave_out_ads() {
    let results = search::results(RESULTS);
    assert_eq!(
        results,
        [
            json!({"title":"egui - An immediate mode GUI written in Rust","url":"https://www.egui.rs/",
                "snippet":"egui is a simple, fast, and highly portable immediate mode GUI library & more."}),
            json!({"title":"egui - Rust","url":"https://docs.rs/egui/latest/egui/?search=a&b","snippet":""}),
        ]
    );
}

#[test]
fn searching_asks_the_endpoint_and_reports_a_refusal() {
    let challenge = "<html><body><div class=\"anomaly-modal\">Are you a robot?</div></body></html>";
    let address = serve(vec![
        ("200 OK", "text/html; charset=utf-8", RESULTS.into()),
        ("202 Accepted", "text/html", challenge.into()),
        ("200 OK", "text/html", challenge.into()),
    ]);
    let network = NetworkSettings::default();
    let run = |query: &str| {
        let network = network.clone();
        let endpoint = format!("{address}/html/");
        let args = json!({ "query": query });
        crate::agent::run_request(
            async move { search::search_at(&network, &endpoint, &args).await },
        )
    };
    let found = run("rust egui").unwrap();
    assert_eq!(found["query"], "rust egui");
    assert_eq!(found["count"], 2);
    assert_eq!(found["results"][0]["url"], "https://www.egui.rs/");
    assert!(run("again").unwrap_err().contains("HTTP 202"));
    assert!(run("again").unwrap_err().contains("fetch_url"));
    assert!(run("   ").unwrap_err().contains("为空"));
}
