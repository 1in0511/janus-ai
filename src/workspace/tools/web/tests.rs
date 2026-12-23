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
    serve_bytes(
        responses
            .into_iter()
            .map(|(status, kind, body)| (status, kind, body.into_bytes()))
            .collect(),
    )
}

fn serve_bytes(responses: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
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
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body);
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
    let count = |page: &Value| page["content"].as_str().unwrap().chars().count();
    assert_eq!(count(&first), PAGE_CHARS);
    assert_eq!(first["start"], 0);
    assert_eq!(first["next_start"], PAGE_CHARS);
    // Read on from where the page stopped, without asking the server again.
    let rest = run(json!({"url": format!("{address}/page#part"), "start": PAGE_CHARS})).unwrap();
    assert_eq!(count(&rest), 9_999);
    assert_eq!(rest["start"], PAGE_CHARS);
    assert!(rest.get("next_start").is_none());
    let past = run(json!({"url": format!("{address}/page"), "start": 50_000})).unwrap();
    assert_eq!(count(&past), 0);
    assert!(past["note"].as_str().unwrap().contains("49999"), "{past}");
    let data = run(json!({"url": format!("{address}/data.json")})).unwrap();
    assert_eq!(data["content"], r#"{"ok":true}"#);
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

#[test]
fn pdfs_and_office_files_are_read_as_their_text_and_read_on_without_fetching_again() {
    let docx = crate::office::tests::zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>报告正文</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    let long = "Quarterly revenue rose. ".repeat(2_000);
    let address = serve_bytes(vec![
        (
            "200 OK",
            "application/pdf",
            crate::office::tests::pdf_saying(&long).into_bytes(),
        ),
        ("200 OK", "application/octet-stream", docx),
        (
            "200 OK",
            "application/octet-stream",
            crate::office::tests::pdf_saying("Served without a name").into_bytes(),
        ),
        (
            "200 OK",
            "application/pdf",
            b"<html>not a PDF</html>".to_vec(),
        ),
        (
            "200 OK",
            "text/html",
            format!(
                "<html><body><p>{}</p></body></html>",
                "page ".repeat(10_000)
            )
            .into_bytes(),
        ),
    ]);
    let network = NetworkSettings::default();
    let run = |args: Value| {
        let network = network.clone();
        crate::agent::run_request(async move { fetch(&network, &args).await })
    };
    let url = format!("{address}/reports/annual%20report.pdf");
    let first = run(json!({ "url": url })).unwrap();
    assert_eq!(first["title"], "annual report.pdf");
    assert_eq!(first["content_type"], "application/pdf");
    assert!(
        first["content"]
            .as_str()
            .unwrap()
            .starts_with("Quarterly revenue rose.")
    );
    assert_eq!(first["next_start"], PAGE_CHARS);
    // Read on from where the page stopped, without asking the server again.
    let rest = run(json!({ "url": url, "start": PAGE_CHARS })).unwrap();
    assert_eq!(rest["title"], "annual report.pdf");
    assert!(rest.get("next_start").is_none());
    assert_eq!(
        first["total_chars"].as_u64().unwrap() as usize,
        PAGE_CHARS + rest["content"].as_str().unwrap().chars().count()
    );
    let word = run(json!({"url": format!("{address}/files/report.docx")})).unwrap();
    assert_eq!(word["content"], "报告正文");
    let unnamed = run(json!({"url": format!("{address}/download?id=7")})).unwrap();
    assert_eq!(unnamed["content"], "Served without a name");
    // A page that only claims to be a PDF is not taken apart as one.
    let page = run(json!({"url": format!("{address}/fake.pdf")})).unwrap_err();
    assert!(page.contains("application/pdf"), "{page}");
    // The address now holds a page: reading on reads the page, not the PDF it held.
    let now = run(json!({ "url": url })).unwrap();
    assert!(now["content"].as_str().unwrap().starts_with("page page"));
    let on = run(json!({ "url": url, "start": PAGE_CHARS })).unwrap();
    assert!(
        on["content"].as_str().unwrap().starts_with("page page"),
        "{on}"
    );
}

#[test]
fn the_parts_of_a_long_page_join_to_the_whole_of_it() {
    let text: String = (0..30_000).map(|word| format!("第{word}页 ")).collect();
    let text = text.trim_end();
    // Sent on to another address, which then stands for the page as well.
    let moved = serve(vec![(
        "200 OK",
        "text/plain; charset=utf-8",
        text.to_owned(),
    )]);
    let address = serve(vec![(
        &*Box::leak(format!("302 Found\r\nLocation: {moved}/whole.txt").into_boxed_str()),
        "text/plain",
        String::new(),
    )]);
    let network = NetworkSettings::default();
    let (mut joined, mut start, mut parts) = (String::new(), 0, 0);
    let mut url = format!("{address}/part.txt");
    loop {
        let (network, args) = (network.clone(), json!({ "url": url, "start": start }));
        let part = crate::agent::run_request(async move { fetch(&network, &args).await }).unwrap();
        assert_eq!(part["start"], start);
        assert_eq!(part["total_chars"], text.chars().count());
        joined.push_str(part["content"].as_str().unwrap());
        parts += 1;
        url = part["url"].as_str().unwrap().to_owned();
        match part["next_start"].as_u64() {
            Some(next) => start = next,
            None => break,
        }
    }
    assert!(parts > 3 && url == format!("{moved}/whole.txt"), "{url}");
    assert!(joined == text);
}

#[test]
fn pages_are_kept_for_a_while_and_only_so_many() {
    let now = std::time::Instant::now();
    let page = |text: &str| Document {
        url: "https://example.com/final".into(),
        kind: "text/html".into(),
        title: String::new(),
        text: text.into(),
        note: None,
    };
    let mut lately = Lately::default();
    lately.keep("https://example.com/a", page("one"), now);
    let read = |lately: &mut Lately, url: &str, after: u64| {
        let page = lately.get(url, now + Duration::from_secs(after))?;
        Some(page.text.to_string())
    };
    assert_eq!(
        read(&mut lately, "https://example.com/a", 899).unwrap(),
        "one"
    );
    assert_eq!(
        read(&mut lately, "https://example.com/final", 0).unwrap(),
        "one"
    );
    assert!(read(&mut lately, "https://example.com/b", 0).is_none());
    // Fetched again, it is what was fetched last.
    lately.keep("https://example.com/a", page("two"), now);
    assert_eq!(
        read(&mut lately, "https://example.com/a", 1).unwrap(),
        "two"
    );
    assert!(read(&mut lately, "https://example.com/a", 900).is_none());
    // The oldest go first when there is too much.
    let long = "x".repeat(6 << 20);
    for name in ["c", "d", "e"] {
        lately.keep(&format!("https://example.com/{name}"), page(&long), now);
    }
    assert!(read(&mut lately, "https://example.com/c", 0).is_none());
    assert!(read(&mut lately, "https://example.com/d", 0).is_some());
    assert!(read(&mut lately, "https://example.com/e", 0).is_some());
}

#[test]
fn an_error_page_is_told_by_what_it_says_and_what_to_try_instead() {
    let page = |title: &str, body: &str| {
        format!(
            "<!doctype html><html><head><title>{title}</title><style>p {{ color: red }}</style>\
             </head><body><nav>Home</nav><p>{body}</p></body></html>"
        )
    };
    let address = serve(vec![
        (
            "404 Not Found",
            "text/html",
            page("Nothing here", "This guide has moved."),
        ),
        (
            "403 Forbidden",
            "text/html",
            page("Just a moment...", "Enable JavaScript"),
        ),
        (
            "401 Unauthorized",
            "application/json",
            r#"{"message":"Bad credentials"}"#.into(),
        ),
        (
            "429 Too Many Requests",
            "text/plain\r\nRetry-After: 30",
            "Slow down".into(),
        ),
        (
            "404 Not Found",
            "application/pdf",
            "%PDF-1.4 \u{1}\u{2}".into(),
        ),
        ("500 Internal Server Error", "text/html", String::new()),
    ]);
    let network = NetworkSettings::default();
    let run = |path: &str| {
        let (network, args) = (network.clone(), json!({"url": format!("{address}{path}")}));
        crate::agent::run_request(async move { fetch(&network, &args).await }).unwrap_err()
    };
    for (path, said) in [
        (
            "/guide/old",
            &[
                "404 Not Found",
                "Nothing here",
                "This guide has moved.",
                "web_search",
                &address,
            ][..],
        ),
        (
            "/b",
            &["403", "Just a moment...", "Enable JavaScript", "web_search"],
        ),
        ("/c", &["401", "Bad credentials", "登录"]),
        ("/d", &["429", "Slow down", "30"]),
    ] {
        let error = run(path);
        for said in said {
            assert!(error.contains(said), "{said}: {error}");
        }
        assert!(!error.contains('<') && !error.contains("color"), "{error}");
    }
    let binary = run("/e.pdf");
    assert!(!binary.contains("PDF"), "{binary}");
    assert!(run("/f").contains("500 Internal Server Error"));
}

#[test]
fn an_error_is_told_also_when_its_page_breaks_off() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for (status, start) in [
            ("429 Too Many Requests\r\nRetry-After: 30", "Slow down"),
            ("404 Not Found", ""),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: 100000\r\n\r\n{start}"
            );
        }
    });
    let run = |path: &str| {
        let network = NetworkSettings::default();
        let args = json!({"url": format!("http://{address}{path}")});
        crate::agent::run_request(async move { fetch(&network, &args).await }).unwrap_err()
    };
    let error = run("/a");
    for said in ["429 Too Many Requests", "Slow down", "Retry-After: 30"] {
        assert!(error.contains(said), "{said}: {error}");
    }
    let error = run("/b");
    assert!(
        error.contains("404 Not Found") && error.contains("web_search"),
        "{error}"
    );
}

#[test]
fn a_document_that_stops_arriving_is_not_read_in_part() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = [0; 4096];
        let _ = stream.read(&mut buffer);
        let pdf = crate::office::tests::pdf_saying("Only the start arrives");
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\n\r\n",
            pdf.len() * 10
        );
        let _ = stream.write_all(pdf.as_bytes());
    });
    let network = NetworkSettings::default();
    let args = json!({"url": format!("http://{address}/paper.pdf")});
    let error = crate::agent::run_request(async move { fetch(&network, &args).await }).unwrap_err();
    assert!(error.contains("中断"), "{error}");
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
        crate::agent::run_request(async move {
            search::search_at(&network, search::Engine::DuckDuckGo, &endpoint, &args).await
        })
    };
    let found = run("rust egui").unwrap();
    assert_eq!(found["query"], "rust egui");
    assert_eq!(found["count"], 2);
    assert_eq!(found["results"][0]["url"], "https://www.egui.rs/");
    assert!(run("again").unwrap_err().contains("HTTP 202"));
    assert!(run("again").unwrap_err().contains("fetch_url"));
    assert!(run("   ").unwrap_err().contains("为空"));
}

const BING_RESULTS: &str = r#"<ol id="b_results">
<li class="b_ad"><h2><a href="https://www.bing.com/aclick?ld=x&amp;u=a1aHR0cHM6Ly9zaG9wLmV4YW1wbGU">Buy now</a></h2></li>
<li class="b_algo" data-id iid=SERP.1><div class="b_tpcn"><a class="tilk" href="https://www.bing.com/ck/a?!&amp;&amp;p=1&amp;u=a1aHR0cHM6Ly93d3cuZWd1aS5ycy8&amp;ntb=1"><div class="tptt">egui.rs</div></a></div><h2><a target="_blank" href="https://www.bing.com/ck/a?!&amp;&amp;p=1&amp;u=a1aHR0cHM6Ly93d3cuZWd1aS5ycy8&amp;ntb=1" h="ID=SERP,1"><strong>egui</strong> - An immediate mode GUI</a></h2><div class="b_caption"><p class="b_lineclamp2"><span class="news_dt">Oct 21, 2025</span>&nbsp;&#0183;&#32;egui is <strong>simple</strong> &amp; fast.</p></div></li>
<li class="b_algo"><h2><a href="https://cn.bing.com/ck/a?p=2&amp;u=a1aHR0cHM6Ly9naXRodWIuY29tL2VtaWxrL2VndWk_dGFiPXJlYWRtZQ&amp;ntb=1">emilk/egui</a></h2></li>
<li class="b_algo"><h2><a href="https://docs.rs/egui/latest/egui/">egui - Rust</a></h2></li>
<li class="b_algo"><h2><a href="/images/search?q=egui">Images of egui</a></h2></li>
<li class="b_algo"><h2><a href="https://www.bing.com/ck/a?u=a1aHR0cHM6Ly93d3cuZWd1aS5ycy8">egui again</a></h2></li>
<li class="b_algo"><h2><a href="https://www.bing.com/ck/a?u=a1bm90IGJhc2U2NA!!">Broken</a></h2></li>
</ol>"#;

#[test]
fn bing_results_decode_their_addresses_and_leave_out_ads_and_bing_pages() {
    let results = search::bing_results(BING_RESULTS);
    assert_eq!(
        results,
        [
            json!({"title":"egui - An immediate mode GUI","url":"https://www.egui.rs/",
                "snippet":"Oct 21, 2025 · egui is simple & fast."}),
            json!({"title":"emilk/egui","url":"https://github.com/emilk/egui?tab=readme","snippet":""}),
            json!({"title":"egui - Rust","url":"https://docs.rs/egui/latest/egui/","snippet":""}),
        ]
    );
}

#[test]
fn a_search_moves_on_to_bing_when_duckduckgo_turns_it_away_or_finds_nothing() {
    let challenge = "<html><div class=\"anomaly-modal\">Are you a robot?</div></html>";
    let address = serve(vec![
        ("200 OK", "text/html", challenge.into()),
        ("200 OK", "text/html; charset=utf-8", BING_RESULTS.into()),
        (
            "200 OK",
            "text/html",
            "<html><body>No results.</body></html>".into(),
        ),
        ("200 OK", "text/html; charset=utf-8", BING_RESULTS.into()),
        ("200 OK", "text/html; charset=utf-8", RESULTS.into()),
        ("503 Service Unavailable", "text/html", String::new()),
        ("200 OK", "text/html", "<html></html>".into()),
    ]);
    let run = |query: &str| {
        let network = NetworkSettings::default();
        let engines = [
            (search::Engine::DuckDuckGo, format!("{address}/html/")),
            (search::Engine::Bing, format!("{address}/search")),
        ];
        let args = json!({ "query": query });
        crate::agent::run_request(async move {
            let engines = engines
                .each_ref()
                .map(|(engine, url)| (*engine, url.as_str()));
            search::search_with(&network, &engines, &args).await
        })
    };
    for _ in 0..2 {
        let (engine, found) = run("egui").unwrap();
        assert_eq!(engine, search::Engine::Bing);
        assert_eq!(found["engine"], "Bing");
        assert_eq!(found["results"][0]["url"], "https://www.egui.rs/");
    }
    let (engine, found) = run("egui").unwrap();
    assert_eq!(engine, search::Engine::DuckDuckGo);
    assert_eq!(found["count"], 2);
    let (engine, found) = run("nothing at all").unwrap();
    assert_eq!(
        (engine, found["count"].as_u64()),
        (search::Engine::Bing, Some(0))
    );
    assert!(run("  ").unwrap_err().contains("为空"));
}

#[test]
fn pages_read_for_a_message_do_not_follow_redirects_to_the_local_network() {
    let address = serve(vec![(
        "302 Found",
        "text/html\r\nLocation: http://192.168.1.1/admin",
        String::new(),
    )]);
    let network = NetworkSettings::default();
    let url = format!("{address}/moved");
    let error = crate::agent::run_request(read_page(&network, &url))
        .err()
        .unwrap();
    assert!(error.contains("内网"), "{error}");
    for (url, expected) in [
        ("https://example.com/a", true),
        ("http://localhost:3000", false),
        ("http://printer.local", false),
        ("http://10.0.0.8", false),
        ("http://[fd00::1]/", false),
        ("http://intranet/", false),
        ("https://93.184.216.34/", true),
        ("http://localhost.:8080/", false),
        ("http://[::ffff:127.0.0.1]/", false),
        ("http://[::ffff:c0a8:101]/", false),
        ("http://100.100.1.1/", false),
        ("http://0.1.2.3/", false),
        ("http://255.255.255.255/", false),
        ("https://[2606:4700::1111]/", true),
        ("http://router.lan/", false),
        ("http://nas.home.arpa/", false),
        ("http://metadata.google.internal/", false),
        ("http://app.localtest.me/", false),
        ("http://10.0.0.1.nip.io/", false),
        ("http://app.192-168-1-1.sslip.io/", false),
        ("http://8.8.8.8.nip.io/", true),
        ("http://[::127.0.0.1]/", false),
        ("http://[64:ff9b::a00:1]/", false),
        ("http://[64:ff9b::808:808]/", true),
        ("http://[fec0::1]/", false),
        ("http://2130706433/", false),
        ("https://www.lan-party.com/", true),
        ("https://home.example.com/", true),
        ("https://release-1-2-3-4.example.com/", true),
    ] {
        assert_eq!(public(&Url::parse(url).unwrap()), expected, "{url}");
    }
}

#[test]
fn pages_read_for_a_message_are_not_read_from_a_name_that_leads_inside() {
    let address = serve(vec![(
        "200 OK",
        "text/html",
        "<p>router settings</p>".into(),
    )]);
    let url = address.replace("127.0.0.1", "localhost");
    let error = crate::agent::run_request(read_page(&NetworkSettings::default(), &url))
        .err()
        .unwrap();
    assert!(error.contains("内网"), "{error}");
}

#[test]
fn a_picture_in_a_reply_is_read_through_the_proxy_and_not_sent_to_the_local_network() {
    let picture = b"\x89PNG picture bytes".to_vec();
    // The proxy answers for a name that leads nowhere without it.
    let proxy = serve_bytes(vec![
        ("200 OK", "image/png", picture.clone()),
        (
            "302 Found",
            "text/html\r\nLocation: http://192.168.1.1/admin",
            Vec::new(),
        ),
    ]);
    let network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: crate::domain::settings::ProxyScope::Both,
        proxy_url: proxy,
        ..Default::default()
    };
    let read = crate::agent::run_request(super::read_picture(
        &network,
        "http://pictures.example/cat.png",
    ))
    .unwrap();
    assert_eq!(read, (picture, Some("image/png".into())));
    let error = crate::agent::run_request(super::read_picture(
        &network,
        "http://pictures.example/moved.png",
    ))
    .unwrap_err();
    assert!(error.contains("内网"), "{error}");
}

#[test]
fn scripts_and_styles_never_hide_the_page_however_their_code_reads() {
    let html = "<html><head><script>for(i=0;i<n;i++){x()}</script></head><body>\
        <p>Visible one</p><SCRIPT type=\"module\">var s = 'it\\'s'; if (a<b && c>d) {}</Script>\
        <p>Visible two</p><style>a<b{color:red}</style><p>Visible three</p>\
        <script>document.write('</div>')</script><p>don't stop <b>here</b></p></body></html>";
    let (_, text) = readable(html, &base());
    assert_eq!(
        text,
        "Visible one\n\nVisible two\n\nVisible three\n\ndon't stop here"
    );
}

#[test]
fn a_link_starting_inside_another_closes_it_as_a_browser_reads_them() {
    let (_, text) = readable("<p><a href='/1'>one<a href='/2'>two</a></p>", &base());
    assert_eq!(
        text,
        "[one](https://docs.example.com/1)[two](https://docs.example.com/2)"
    );
    // Many never closed take no longer than as many closed.
    let started = std::time::Instant::now();
    let html = format!(
        "<p>{}{}</p>",
        "<a href='/x'>word ".repeat(40_000),
        "</a>".repeat(40_000)
    );
    let (_, text) = readable(&html, &base());
    assert!(
        text.starts_with("[word](https://docs.example.com/x)"),
        "{}",
        &text[..80]
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_tag_never_closed_ends_the_page_at_once() {
    let started = std::time::Instant::now();
    let html = format!("<p>Kept</p>{}", "a<b ".repeat(200_000));
    let (_, text) = readable(&html, &base());
    assert_eq!(text, "Kept\n\na");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // A stray quote in a tag does not run on to the end either.
    let (_, text) = readable("<p title='it>Shown</p><p>And this</p>", &base());
    assert_eq!(text, "Shown\n\nAnd this");
}

#[test]
fn the_longest_article_is_the_content_and_ones_inside_it_stay_there() {
    let teaser = "A teaser card that is long enough to pass for content. ".repeat(5);
    let story = "The story itself, which goes on for a while. ".repeat(10);
    let html = format!(
        "<body><article><p>{teaser}</p></article><article><h1>Story</h1><p>{story}</p>\
         <article><p>A quoted post</p></article><p>The end of the story.</p></article></body>"
    );
    let (_, text) = readable(&html, &base());
    assert!(text.starts_with("# Story"), "{text}");
    assert!(text.contains("A quoted post") && text.ends_with("The end of the story."));
    assert!(!text.contains("teaser"), "{text}");
}

#[test]
fn a_link_around_a_block_in_preformatted_text_does_not_break_the_page() {
    let (_, text) = readable(
        "<pre>x\n\n  <a href=\"https://e.example/\"><div>中</div></a></pre><p>after</p>",
        &base(),
    );
    assert!(text.contains('中') && text.ends_with("after"), "{text}");
}

#[test]
fn pages_are_read_in_the_charset_they_name() {
    // "中文网页" in GBK.
    let gbk = b"<html><body><p>\xd6\xd0\xce\xc4\xcd\xf8\xd2\xb3</p></body></html>";
    assert!(body_text(gbk, "text/html; charset=gbk").contains("中文网页"));
    let mut meta = b"<html><head><meta charset=\"GB2312\"></head><body>".to_vec();
    meta.extend_from_slice(&gbk[12..]);
    assert!(body_text(&meta, "text/html").contains("中文网页"));
    let mut equivalent =
        b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=shift_jis\">".to_vec();
    equivalent.extend_from_slice(b"\x93\xfa\x96\x7b\x8c\xea");
    assert!(body_text(&equivalent, "text/html").ends_with("日本語"));
    // Nothing named: UTF-8, else GBK when it reads as GBK.
    assert_eq!(body_text("中文".as_bytes(), ""), "中文");
    assert_eq!(body_text(b"\xd6\xd0\xce\xc4", "text/plain"), "中文");
    assert_eq!(
        body_text(b"\xef\xbb\xbfBOM", "text/html; charset=gbk"),
        "BOM"
    );
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("页".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    assert_eq!(body_text(&utf16, ""), "页");
}

#[test]
fn a_page_that_stops_arriving_part_way_is_read_as_far_as_it_came() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = [0; 4096];
        let _ = stream.read(&mut buffer);
        let start = "<html><body><p>The first part of a long page.</p>";
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 100000\r\n\r\n{start}"
        );
    });
    let network = NetworkSettings::default();
    let args = json!({"url": format!("http://{address}/long")});
    let page = crate::agent::run_request(async move { fetch(&network, &args).await }).unwrap();
    assert_eq!(page["content"], "The first part of a long page.", "{page}");
    assert!(
        page["note"].as_str().unwrap().contains("connection closed"),
        "{page}"
    );
}

#[test]
fn text_sent_as_bytes_of_no_type_is_read_and_binary_files_are_not() {
    let address = serve(vec![
        (
            "200 OK",
            "application/octet-stream",
            "fn main() {\n    println!(\"héllo\");\n}\n".into(),
        ),
        (
            "200 OK",
            "application/octet-stream",
            "PK\u{3}\u{4}\0\0data".into(),
        ),
        (
            "200 OK",
            "application/octet-stream",
            "\0\u{1}\u{2}binary".into(),
        ),
    ]);
    let network = NetworkSettings::default();
    let run = |path: &str| {
        let network = network.clone();
        let args = json!({"url": format!("{address}/{path}")});
        crate::agent::run_request(async move { fetch(&network, &args).await })
    };
    let source = run("main.rs").unwrap();
    assert_eq!(
        source["content"],
        "fn main() {\n    println!(\"héllo\");\n}\n"
    );
    // A damaged archive says so; other binary files are not read.
    let archive = run("files.zip").unwrap_err();
    assert!(archive.contains("损坏"), "{archive}");
    let binary = run("blob.bin").unwrap_err();
    assert!(binary.contains("application/octet-stream"), "{binary}");
}

/// A page on the internet cannot reach this computer or the local network by a name: one
/// it redirects to must resolve to the internet, and its own keeps the kind of address
/// it first had. A name chosen for a page that is local all along, as an intranet's,
/// stays reachable.
#[test]
fn names_that_turn_out_local_are_refused_where_a_page_could_use_them() {
    let settled = Settled::new(&Url::parse("https://example.com/page").unwrap());
    let at = |ips: &[&str]| -> Vec<std::net::SocketAddr> {
        ips.iter()
            .map(|ip| std::net::SocketAddr::new(ip.parse().unwrap(), 0))
            .collect()
    };
    assert!(
        settled
            .settle("rebind.example.net", &at(&["192.168.1.1"]))
            .is_err()
    );
    assert!(
        settled
            .settle("cdn.example.net", &at(&["93.184.215.14"]))
            .is_ok()
    );
    assert!(
        settled
            .settle("example.com", &at(&["93.184.215.14"]))
            .is_ok()
    );
    assert!(settled.settle("example.com", &at(&["127.0.0.1"])).is_err());
    assert!(
        settled
            .settle("EXAMPLE.com", &at(&["93.184.215.14", "::ffff:10.0.0.1"]))
            .is_err()
    );
    let intranet = Settled::new(&Url::parse("https://wiki.example.org/").unwrap());
    for _ in 0..2 {
        assert!(
            intranet
                .settle("wiki.example.org", &at(&["10.1.2.3"]))
                .is_ok()
        );
    }
    // A name looked up before its call was allowed, which led to the internet then,
    // leads nowhere else when the page is read; one that led inside, asked for as such,
    // still does.
    let wiki = Url::parse("https://wiki.example.org/").unwrap();
    assert!(
        Settled::looked_up(&wiki, Some(false))
            .settle("wiki.example.org", &at(&["10.1.2.3"]))
            .is_err()
    );
    assert!(
        Settled::looked_up(&wiki, Some(true))
            .settle("wiki.example.org", &at(&["10.1.2.3"]))
            .is_ok()
    );
    // Through the resolver, as a connection asks it.
    let refused = crate::agent::run_request(async {
        Ok(
            reqwest::dns::Resolve::resolve(&settled, "localhost".parse().unwrap())
                .await
                .err()
                .map(|error| error.to_string()),
        )
    })
    .unwrap();
    assert_eq!(refused.as_deref(), Some(LocalAddress.to_string().as_str()));
}
