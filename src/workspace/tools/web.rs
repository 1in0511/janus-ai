//! `fetch_url`: a web page or text file as readable text. HTML becomes plain text with
//! Markdown headings, lists, links and code blocks; navigation, scripts and styles are
//! left out, and the page's `main` or `article` is preferred when it has one.
use crate::domain::settings::{NetworkSettings, ProxyMode};
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) mod search;

/// What one call returns; `start` reads further.
const PAGE_CHARS: usize = 40_000;
/// What a response may carry before reading stops.
const BODY_BYTES: usize = 5 << 20;

pub(super) async fn fetch(network: &NetworkSettings, args: &Value) -> Result<Value, String> {
    fetch_from(network, args, false).await
}

/// Reads a page as `fetch_url` does; with `public_only`, redirects to this computer or
/// the local network are not followed.
async fn fetch_from(
    network: &NetworkSettings,
    args: &Value,
    public_only: bool,
) -> Result<Value, String> {
    let address = super::string(args, "url")?;
    let url = Url::parse(address.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or(t!(
            "url 应为完整的 http:// 或 https:// 地址",
            "url should be a full http:// or https:// address"
        ))?;
    let start = args.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
    let client = if public_only {
        client_with(network, &url, public_redirects())?
    } else {
        client(network, &url)?
    };
    let mut response = client
        .get(url.clone())
        .header(
            reqwest::header::ACCEPT,
            "text/html, text/plain, text/markdown, application/json, */*;q=0.5",
        )
        .send()
        .await
        .map_err(|error| describe(&error))?;
    let status = response.status();
    let final_url = response.url().clone();
    let kind = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut body = Vec::new();
    let mut truncated_body = false;
    while let Some(chunk) = response.chunk().await.map_err(|error| describe(&error))? {
        body.extend_from_slice(&chunk);
        if body.len() > BODY_BYTES {
            body.truncate(BODY_BYTES);
            truncated_body = true;
            break;
        }
    }
    if !status.is_success() {
        let detail: String = String::from_utf8_lossy(&body)
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        return Err(tf!(
            "HTTP {}：{}",
            "HTTP {}: {}",
            status.as_u16(),
            detail.trim()
        ));
    }
    let text = String::from_utf8_lossy(&body);
    let html = kind.contains("html") || (kind.is_empty() && looks_like_html(&text));
    let textual = html
        || kind.starts_with("text/")
        || kind.contains("json")
        || kind.contains("xml")
        || kind.contains("javascript")
        || kind.is_empty();
    if !textual {
        return Err(tf!(
            "不支持的内容类型 {kind}：fetch_url 只读取网页和文本",
            "Unsupported content type {kind}: fetch_url reads web pages and text only"
        ));
    }
    let (title, text) = if html {
        readable(&text, &final_url)
    } else {
        (String::new(), text.into_owned())
    };
    let total = text.chars().count();
    let page: String = text.chars().skip(start).take(PAGE_CHARS).collect();
    let end = start + page.chars().count();
    let mut output = json!({
        "url": final_url.as_str(),
        "content_type": kind,
        "total_chars": total,
        "text": page,
    });
    if !title.is_empty() {
        output["title"] = json!(title);
    }
    if end < total {
        output["next_start"] = json!(end);
    }
    if truncated_body {
        output["note"] = json!("The page was cut off after 5 MiB.");
    }
    Ok(output)
}

/// A web page read for a message, as readable text.
pub(crate) struct Page {
    pub title: String,
    pub url: String,
    pub text: String,
    /// The page goes on past what was read.
    pub more: bool,
}

/// Reads the start of the page at `url` as text, as `fetch_url` does, following
/// redirects only to public addresses.
pub(crate) async fn read_page(network: &NetworkSettings, url: &str) -> Result<Page, String> {
    let output = fetch_from(network, &json!({ "url": url }), true).await?;
    let field = |key: &str| output[key].as_str().unwrap_or_default().to_owned();
    Ok(Page {
        title: field("title"),
        url: field("url"),
        text: field("text"),
        more: output.get("next_start").is_some(),
    })
}

fn looks_like_html(text: &str) -> bool {
    let head: String = text
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    head.contains("<html") || head.contains("<!doctype html")
}

fn client(network: &NetworkSettings, url: &Url) -> Result<reqwest::Client, String> {
    client_with(network, url, reqwest::redirect::Policy::limited(5))
}

/// At most five redirects, none of them to this computer or the local network.
fn public_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error(t!("重定向次数过多", "Too many redirects"))
        } else if !public(attempt.url()) {
            attempt.error(LocalRedirect)
        } else {
            attempt.follow()
        }
    })
}

/// A redirect to this computer or the local network, refused for pages read on the
/// model's behalf.
#[derive(Debug)]
struct LocalRedirect;

impl std::fmt::Display for LocalRedirect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(t!(
            "网页跳转到了本机或内网地址",
            "The page redirected to this computer or the local network"
        ))
    }
}

impl std::error::Error for LocalRedirect {}

/// Whether `url` names a host on the internet, not this computer or the local network:
/// localhost, `.local` names, private, link-local and unique-local addresses, and
/// names without a dot are not.
pub(crate) fn public(url: &Url) -> bool {
    use std::net::IpAddr;
    let Some(host) = url.host_str().filter(|host| !host.is_empty()) else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return false;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            !(ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified())
        }
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            !(ip.is_loopback()
                || ip.is_unspecified()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80)
        }
        Err(_) => host.contains('.'),
    }
}

fn client_with(
    network: &NetworkSettings,
    url: &Url,
    redirects: reqwest::redirect::Policy,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; Janus/",
            env!("CARGO_PKG_VERSION"),
            ")"
        ))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .redirect(redirects);
    let loopback = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    builder = match network.for_tools() {
        _ if loopback => builder.no_proxy(),
        ProxyMode::Auto => builder,
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom => {
            network.validate()?;
            builder.no_proxy().proxy(
                reqwest::Proxy::all(network.proxy_url.trim())
                    .map_err(|_| t!("代理地址无效", "The proxy URL is not valid"))?,
            )
        }
    };
    builder = network.trust(builder)?;
    builder.build().map_err(|_| {
        t!(
            "无法初始化网络客户端",
            "Could not set up the network client"
        )
        .into()
    })
}

fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        t!("请求超时", "The request timed out").into()
    } else if error.is_redirect() {
        let local = std::error::Error::source(error)
            .is_some_and(|source| source.downcast_ref::<LocalRedirect>().is_some());
        if local {
            LocalRedirect.to_string()
        } else {
            t!("重定向次数过多", "Too many redirects").into()
        }
    } else if error.is_connect() {
        t!(
            "无法连接，请检查地址、网络和代理",
            "Could not connect; check the address, network and proxy"
        )
        .into()
    } else {
        t!("连接中断", "The connection was interrupted").into()
    }
}

/// Elements whose content is never text to read.
const SKIPPED: [&str; 12] = [
    "script", "style", "noscript", "template", "svg", "nav", "footer", "iframe", "object",
    "canvas", "select", "head",
];
const BLOCKS: [&str; 24] = [
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "aside",
    "table",
    "tr",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "blockquote",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "details",
    "summary",
    "address",
    "hr",
    "body",
];

/// The page title and its readable text; the `main` or `article` element alone when it
/// holds enough text to be the page's content.
pub(super) fn readable(html: &str, base: &Url) -> (String, String) {
    let title = element_text(html, "title")
        .map(|t| decode(t.split_whitespace().collect::<Vec<_>>().join(" ").as_str()))
        .unwrap_or_default();
    for tag in ["main", "article"] {
        if let Some(inner) = element_text(html, tag) {
            let text = convert(inner, base);
            if text.chars().count() >= 200 {
                return (title, text);
            }
        }
    }
    (title, convert(html, base))
}

/// The inside of the first `<tag …>…</tag>`, matched without regard to case.
fn element_text<'a>(html: &'a str, tag: &str) -> Option<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let mut from = 0;
    let start = loop {
        let at = from + lower[from..].find(&open)?;
        let next = lower.as_bytes().get(at + open.len()).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) {
            break at + lower[at..].find('>')? + 1;
        }
        from = at + open.len();
    };
    let end = start + lower[start..].find(&format!("</{tag}"))?;
    html.get(start..end)
}

fn convert(html: &str, base: &Url) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut skipping: Option<String> = None;
    let mut preformatted = 0_usize;
    // Where each open link's text starts in `out`, and where it points.
    let mut links: Vec<(usize, Option<String>)> = Vec::new();
    while !rest.is_empty() {
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        if rest.starts_with('<') {
            let Some((tag, after)) = parse_tag(rest) else {
                if skipping.is_none() {
                    out.push('<');
                }
                rest = &rest[1..];
                continue;
            };
            rest = after;
            if let Some(skipped) = &skipping {
                // `</head>` may be left out; the body ends it all the same.
                let ends_head = skipped == "head" && !tag.closing && tag.name == "body";
                if (tag.closing && &tag.name == skipped) || ends_head {
                    skipping = None;
                }
                continue;
            }
            let name = tag.name.as_str();
            if !tag.closing && !tag.self_closing && SKIPPED.contains(&name) {
                skipping = Some(tag.name.clone());
                continue;
            }
            match (name, tag.closing) {
                ("br", _) => out.push('\n'),
                ("li", false) => {
                    newline(&mut out, 1);
                    out.push_str("- ");
                }
                ("pre", false) => {
                    newline(&mut out, 2);
                    out.push_str("```\n");
                    preformatted += 1;
                }
                ("pre", true) => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str("```");
                    newline(&mut out, 2);
                    preformatted = preformatted.saturating_sub(1);
                }
                ("td" | "th", true) => out.push_str(" | "),
                ("a", false) => {
                    let href = tag
                        .attribute("href")
                        .and_then(|href| base.join(&decode(href)).ok())
                        .filter(|url| matches!(url.scheme(), "http" | "https"))
                        .map(String::from);
                    links.push((out.len(), href));
                }
                ("a", true) => {
                    if let Some((start, Some(href))) = links.pop() {
                        // A block inside the link may have taken back spaces before it.
                        let start = start.min(out.len());
                        let text = out[start..].trim();
                        if !text.is_empty() && !text.contains('\n') && text != href {
                            let text = text.to_owned();
                            out.truncate(start);
                            out.push_str(&format!("[{text}]({href})"));
                        }
                    }
                }
                (heading, false) if is_heading(heading) => {
                    newline(&mut out, 2);
                    let level = heading[1..].parse::<usize>().unwrap_or(1);
                    out.push_str(&"#".repeat(level));
                    out.push(' ');
                }
                (heading, true) if is_heading(heading) => newline(&mut out, 2),
                (block, _) if BLOCKS.contains(&block) => newline(&mut out, 2),
                _ => {}
            }
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        let (text, after) = rest.split_at(end);
        rest = after;
        if skipping.is_some() {
            continue;
        }
        let text = decode(text);
        if preformatted > 0 {
            out.push_str(&text);
        } else {
            for (index, word) in text.split_whitespace().enumerate() {
                let joined = index > 0 || text.starts_with(char::is_whitespace);
                if joined && !out.is_empty() && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
                out.push_str(word);
            }
            if text.ends_with(char::is_whitespace) && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        }
    }
    tidy(&out)
}

fn is_heading(name: &str) -> bool {
    name.len() == 2 && name.starts_with('h') && (b'1'..=b'6').contains(&name.as_bytes()[1])
}

/// Ends the current line and leaves at most `blank + 1` line breaks.
fn newline(out: &mut String, breaks: usize) {
    while out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() {
        return;
    }
    let present = out.len() - out.trim_end_matches('\n').len();
    for _ in present..breaks {
        out.push('\n');
    }
}

/// Trailing spaces off every line, and no more than one blank line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_owned()
}

struct Tag {
    name: String,
    closing: bool,
    self_closing: bool,
    attributes: String,
}

impl Tag {
    fn attribute(&self, key: &str) -> Option<&str> {
        let lower = self.attributes.to_ascii_lowercase();
        let mut from = 0;
        while let Some(found) = lower[from..].find(key) {
            let at = from + found;
            from = at + key.len();
            let before = lower[..at].chars().last();
            if before.is_some_and(|c| !c.is_whitespace()) {
                continue;
            }
            let rest = self.attributes[from..].trim_start();
            let Some(rest) = rest.strip_prefix('=') else {
                continue;
            };
            let rest = rest.trim_start();
            return Some(match rest.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let inner = &rest[1..];
                    &inner[..inner.find(quote).unwrap_or(inner.len())]
                }
                _ => &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())],
            });
        }
        None
    }
}

/// A tag at the start of `text`, and the text after it; `None` when `<` starts no tag.
fn parse_tag(text: &str) -> Option<(Tag, &str)> {
    let inner = &text[1..];
    let closing = inner.starts_with('/');
    let inner = inner.strip_prefix('/').unwrap_or(inner);
    if inner.starts_with('!') || inner.starts_with('?') {
        let end = inner.find('>')?;
        return Some((
            Tag {
                name: String::new(),
                closing,
                self_closing: true,
                attributes: String::new(),
            },
            &inner[end + 1..],
        ));
    }
    if !inner.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let name_end = inner
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(inner.len());
    let name = inner[..name_end].to_ascii_lowercase();
    // The tag ends at the first `>` outside quotes.
    let mut quote = None;
    let mut end = None;
    for (index, c) in inner[name_end..].char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => {
                end = Some(name_end + index);
                break;
            }
            _ => {}
        }
    }
    let end = end?;
    let attributes = inner[name_end..end].to_owned();
    let self_closing = attributes.trim_end().ends_with('/')
        || matches!(
            name.as_str(),
            "br" | "hr" | "img" | "meta" | "link" | "input"
        );
    Some((
        Tag {
            name,
            closing,
            self_closing,
            attributes,
        },
        &inner[end + 1..],
    ))
}

/// Character references: the common named ones and every numeric one.
fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[1..]
            .find(';')
            .map(|end| end + 1)
            .filter(|&end| end <= 12)
        else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = if let Some(number) = name.strip_prefix('#') {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => number.parse().ok(),
            };
            code.and_then(char::from_u32)
        } else {
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "bull" => Some('•'),
                "middot" => Some('·'),
                "times" => Some('×'),
                _ => None,
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "web/tests.rs"]
mod tests;
