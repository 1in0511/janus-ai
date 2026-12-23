//! `fetch_url`: a web page or text file as readable text. HTML becomes plain text with
//! Markdown headings, lists, links and code blocks; navigation, scripts and styles are
//! left out, and the page's `main` or `article` is preferred when it has one.
use crate::domain::settings::{NetworkSettings, ProxyMode};
use janus::core::Lock;
use reqwest::Url;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) mod search;

/// What one call returns; `start` reads further.
const PAGE_CHARS: usize = 40_000;
/// What a response may carry before reading stops; a PDF or Office file may carry more.
const BODY_BYTES: usize = 5 << 20;
const DOCUMENT_BYTES: usize = 32 << 20;
/// Most text kept from a document.
const DOCUMENT_TEXT: usize = 8 << 20;
/// How long a page is kept to be read on, and most bytes of text of all that are kept.
const KEPT_FOR: Duration = Duration::from_secs(15 * 60);
const KEPT_BYTES: usize = 16 << 20;

/// The Office file a media type names.
fn office_type(kind: &str) -> Option<crate::office::Kind> {
    use crate::office::Kind;
    let kind = kind.split(';').next().unwrap_or_default().trim();
    Some(match kind {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Kind::Word,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Kind::Excel,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            Kind::PowerPoint
        }
        "application/msword" => Kind::Doc,
        "application/vnd.ms-excel" => Kind::Xls,
        "application/vnd.ms-powerpoint" => Kind::Ppt,
        "application/vnd.oasis.opendocument.text" => Kind::OpenText,
        "application/vnd.oasis.opendocument.spreadsheet" => Kind::OpenSheet,
        "application/vnd.oasis.opendocument.presentation" => Kind::OpenSlides,
        "application/epub+zip" => Kind::Epub,
        "application/rtf" | "text/rtf" => Kind::Rtf,
        _ => return None,
    })
}

/// A page or document read from the web: where it ended up, its type, its title or file
/// name, its text, and what the model is to know of it besides.
#[derive(Clone)]
struct Document {
    url: String,
    kind: String,
    title: String,
    text: std::sync::Arc<str>,
    note: Option<String>,
}

impl Document {
    /// What one call returns of the text, from the character numbered `start` on.
    fn page(&self, start: usize) -> Value {
        let total = self.text.chars().count();
        let content: String = self.text.chars().skip(start).take(PAGE_CHARS).collect();
        let next = start + content.chars().count();
        let mut output = json!({
            "url": self.url,
            "content_type": self.kind,
            "start": start,
            "total_chars": total,
            "content": content,
        });
        if !self.title.is_empty() {
            output["title"] = json!(self.title);
        }
        if next < total {
            output["next_start"] = json!(next);
        }
        let past = (start > 0 && start >= total)
            .then(|| format!("start is past the end of the page, which has {total} characters."));
        if let Some(note) = past.or_else(|| self.note.clone()) {
            output["note"] = json!(note);
        }
        output
    }
}

/// The pages read lately, the oldest first, each with the address it was asked for and
/// the time, so that reading one on takes no other download and goes on in the same text.
#[derive(Default)]
struct Lately(Vec<(String, Instant, Document)>);

impl Lately {
    /// The page at `url`, asked for or ended up at, unless too long has passed.
    fn get(&mut self, url: &str, now: Instant) -> Option<Document> {
        self.0
            .retain(|(_, read, _)| now.duration_since(*read) < KEPT_FOR);
        self.0
            .iter()
            .rev()
            .find(|(asked, _, page)| asked == url || page.url == url)
            .map(|(_, _, page)| page.clone())
    }

    fn keep(&mut self, url: &str, page: Document, now: Instant) {
        self.0.retain(|(asked, _, _)| asked != url);
        self.0.push((url.to_owned(), now, page));
        let mut bytes: usize = self.0.iter().map(|(_, _, page)| page.text.len()).sum();
        while bytes > KEPT_BYTES {
            bytes -= self.0.remove(0).2.text.len();
        }
    }
}

static LATELY: std::sync::Mutex<Lately> = std::sync::Mutex::new(Lately(Vec::new()));

/// What `pdf::text` found wrong, said for the model.
fn pdf_problem(problem: crate::pdf::Problem) -> String {
    use crate::pdf::Problem;
    match problem {
        Problem::NotPdf => t!("这个 PDF 已损坏", "The PDF is damaged"),
        Problem::Encrypted => t!(
            "这个 PDF 需要密码才能打开",
            "The PDF needs a password to open"
        ),
        Problem::NoText => t!(
            "这个 PDF 没有可提取的文字（可能是扫描件）",
            "The PDF has no text to take out (it may be a scan)"
        ),
        Problem::Unmapped => t!(
            "这个 PDF 的字体没有说明每个字是什么，无法取出文字",
            "The PDF draws its text with fonts that do not say which characters they are, so its text cannot be taken out"
        ),
    }
    .to_owned()
}

pub(super) async fn fetch(network: &NetworkSettings, args: &Value) -> Result<Value, String> {
    fetch_from(network, args, false).await
}

/// Reads a page as `fetch_url` does. For a page on the internet, or any one read
/// `for_message`, redirects to this computer or the local network are not followed; and
/// what is wrong with one read for a message is told in short, as the user reads it.
async fn fetch_from(
    network: &NetworkSettings,
    args: &Value,
    for_message: bool,
) -> Result<Value, String> {
    let address = super::string(args, "url")?;
    let url = Url::parse(address.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or(t!(
            "url 应为完整的 http:// 或 https:// 地址",
            "url should be a full http:// or https:// address"
        ))?;
    let start = super::number(args, "start").unwrap_or(0) as usize;
    // What follows a `#` is a place in the page, not another page.
    let mut asked = url.clone();
    asked.set_fragment(None);
    if start > 0
        && let Some(page) = LATELY.locked().get(asked.as_str(), Instant::now())
    {
        return Ok(page.page(start));
    }
    // A page on the internet may not send the request on to this computer or the local
    // network; one there already, such as a development server, may. Where the name was
    // looked up before the call was allowed, it is read only from where it led then.
    let inside = args[super::INSIDE].as_bool();
    let client = if for_message || public(&url) && inside != Some(true) {
        let settled = Settled::looked_up(&url, inside);
        client_with(network, &url, public_redirects(), Some(settled))?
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
    let mut final_url = response.url().clone();
    final_url.set_fragment(None);
    let wait = response.headers().get(reqwest::header::RETRY_AFTER);
    let wait = wait.and_then(|wait| Some(wait.to_str().ok()?.chars().take(40).collect::<String>()));
    let kind = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // A PDF or Office file, by its type or the end of its address.
    let name = final_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(|name| {
            percent_encoding::percent_decode_str(name)
                .decode_utf8_lossy()
                .into_owned()
        })
        .unwrap_or_default();
    let office = crate::office::kind(&name).or_else(|| office_type(&kind));
    let named_pdf = kind.contains("application/pdf") || name.to_ascii_lowercase().ends_with(".pdf");
    let most = if named_pdf || office.is_some() {
        DOCUMENT_BYTES
    } else {
        BODY_BYTES
    };
    let mut body = Vec::new();
    let mut truncated_body = false;
    // A page that stops arriving part way, by timing out or a closed connection, is
    // read as far as it came.
    let mut cut_short = None;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => break,
            // The status tells what is wrong, whether or not all of its page came.
            Err(_) if !status.is_success() => break,
            Err(error) if !body.is_empty() => {
                cut_short = Some(error.is_timeout());
                break;
            }
            Err(error) => return Err(describe(&error)),
        }
        if body.len() > most {
            body.truncate(most);
            truncated_body = true;
            break;
        }
    }
    if !status.is_success() {
        let (title, text) = page_text(body, &kind, &final_url)
            .await?
            .unwrap_or_default();
        if for_message {
            return Err(refusal(status, &title, "", 80));
        }
        let mut told = refusal(status, &title, &text, 300);
        if let Some(next) = instead(status, &final_url, wait.as_deref()) {
            told.push('\n');
            told.push_str(&next);
        }
        return Err(told);
    }
    let pdf = body[..body.len().min(1024)]
        .windows(5)
        .any(|window| window == b"%PDF-")
        && (named_pdf || body.starts_with(b"%PDF-"));
    let office = office.filter(|kind| kind.holds(&body));
    if pdf || office.is_some() {
        if truncated_body {
            return Err(tf!(
                "文件超过 {} MiB，fetch_url 无法读取",
                "The file is larger than {} MiB, more than fetch_url reads",
                DOCUMENT_BYTES >> 20
            ));
        }
        // Part of a document cannot be taken apart as the whole of it.
        if let Some(timed_out) = cut_short {
            return Err(tf!(
                "文件只下载了 {} KiB 就中断了（{}），无法读取，请稍后再试",
                "The file stopped arriving after {} KiB ({}), so it cannot be read; try again later",
                body.len().div_ceil(1024),
                if timed_out {
                    t!("请求超时", "the request timed out")
                } else {
                    t!("连接已关闭", "the connection closed")
                }
            ));
        }
        // Taken apart off the async thread, so a wait on it can give up.
        let text = tokio::task::spawn_blocking(move || match office {
            Some(office) if !pdf => crate::office::text(office, &body, DOCUMENT_TEXT),
            _ => crate::pdf::text(&body, DOCUMENT_TEXT).map_err(pdf_problem),
        })
        .await
        .map_err(|_| t!("无法读取这个文件", "This file could not be read").to_owned())??;
        let document = Document {
            url: final_url.to_string(),
            kind,
            title: name,
            text: text.into(),
            note: None,
        };
        LATELY
            .locked()
            .keep(asked.as_str(), document.clone(), Instant::now());
        return Ok(document.page(start));
    }
    let arrived = body.len();
    let Some((title, text)) = page_text(body, &kind, &final_url).await? else {
        return Err(tf!(
            "不支持的内容类型 {kind}：fetch_url 只读取网页和文本",
            "Unsupported content type {kind}: fetch_url reads web pages and text only"
        ));
    };
    let note = match cut_short {
        Some(timed_out) => Some(format!(
            "The page stopped arriving after {} KiB ({}), so it ends early.",
            arrived.div_ceil(1024),
            if timed_out {
                "the request timed out"
            } else {
                "the connection closed"
            }
        )),
        None => truncated_body.then(|| format!("The page was cut off after {} MiB.", most >> 20)),
    };
    let page = Document {
        url: final_url.to_string(),
        kind,
        title,
        text: text.into(),
        note,
    };
    LATELY
        .locked()
        .keep(asked.as_str(), page.clone(), Instant::now());
    Ok(page.page(start))
}

/// The title and the text of a page, `None` for what is neither a page nor text. Worked
/// out off the request's thread, which can hear of a stop meanwhile.
async fn page_text(
    body: Vec<u8>,
    kind: &str,
    url: &reqwest::Url,
) -> Result<Option<(String, String)>, String> {
    let (kind, url) = (kind.to_owned(), url.clone());
    let work = move || {
        text_of(&body, &kind).map(|(text, html)| match html {
            true => readable(&text, &url),
            false => (String::new(), text),
        })
    };
    let text = tokio::task::spawn_blocking(work).await;
    text.map_err(|_| crate::crash::internal_error())
}

/// The body as text and whether it is HTML; `None` for what is neither a page nor text.
fn text_of(body: &[u8], kind: &str) -> Option<(String, bool)> {
    let text = body_text(body, kind);
    let html = kind.contains("html") || (kind.is_empty() && looks_like_html(&text));
    let textual = html
        || kind.starts_with("text/")
        || kind.contains("json")
        || kind.contains("xml")
        || kind.contains("javascript")
        || kind.is_empty()
        // Servers send source files and logs they do not know as bytes.
        || (kind.starts_with("application/octet-stream") && plain_text(body));
    textual.then_some((text, html))
}

/// What is told of an answer that is an error: its status and what its page says, `title`
/// first, at most `most` characters of each.
fn refusal(status: reqwest::StatusCode, title: &str, text: &str, most: usize) -> String {
    let line = |text: &str| -> String {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        crate::workspace::knowledge::opening(&line, most)
    };
    let (title, text) = (line(title), line(text));
    let said = if text.contains(&title) {
        text
    } else if text.is_empty() {
        title
    } else {
        format!("{title} · {text}")
    };
    let mut told = format!("HTTP {status}");
    if !said.is_empty() {
        told.push_str(": ");
        told.push_str(&said);
    }
    told
}

/// What the model may try to get at the content of a page that was refused.
fn instead(status: reqwest::StatusCode, url: &Url, wait: Option<&str>) -> Option<String> {
    Some(match status.as_u16() {
        401 => t!(
            "这个页面要登录才能看，而 fetch_url 没有账号：换一个公开的来源，或请用户提供内容",
            "The page needs a sign-in, and fetch_url has no account: read a public source, or ask the user for the content"
        )
        .to_owned(),
        403 => t!(
            "网站不让这样读取这个页面：用 web_search 找别的来源，或请用户提供内容",
            "The site does not let the page be read this way: find another source with web_search, or ask the user for the content"
        )
        .to_owned(),
        404 | 410 => {
            let site = url.origin().ascii_serialization();
            tf!(
                "地址可能有误或已失效：从 {site} 找这个页面，或用 web_search 搜索",
                "The address may be wrong or out of date: look for the page from {site}, or with web_search"
            )
        }
        429 => match wait {
            Some(wait) => tf!(
                "请求太频繁：过一会儿再试（Retry-After: {wait}），或换一个来源",
                "Too many requests: try again later (Retry-After: {wait}), or read another source"
            ),
            None => t!(
                "请求太频繁：过一会儿再试，或换一个来源",
                "Too many requests: try again later, or read another source"
            )
            .to_owned(),
        },
        _ => return None,
    })
}

/// Whether bytes of no named type read as UTF-8 text: no NUL byte and valid UTF-8 near
/// the start, a character cut off at its end allowed.
fn plain_text(body: &[u8]) -> bool {
    let start = &body[..body.len().min(8192)];
    !start.contains(&0)
        && match std::str::from_utf8(start) {
            Ok(_) => true,
            Err(error) => error.error_len().is_none(),
        }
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
/// redirects only to public addresses. A name that leads to this computer or the local
/// network, as a NAS's or a tailnet's can however public it looks, is not read: the
/// page would go to the model unasked.
pub(crate) async fn read_page(network: &NetworkSettings, url: &str) -> Result<Page, String> {
    let output = fetch_from(network, &json!({ "url": url, super::INSIDE: false }), true).await?;
    let field = |key: &str| output[key].as_str().unwrap_or_default().to_owned();
    Ok(Page {
        title: field("title"),
        url: field("url"),
        text: field("content"),
        more: output.get("next_start").is_some(),
    })
}

/// The most a picture a reply shows from the web is read, as one on this computer.
const PICTURE_BYTES: usize = 20 << 20;

/// A picture a reply shows from `url`, which the user chose to load: read as pages are,
/// through the proxy and certificates set for tools, and sent on by a redirect only to
/// the internet unless it is on this computer or the local network itself. Its bytes,
/// and the type the server names.
pub(crate) async fn read_picture(
    network: &NetworkSettings,
    url: &str,
) -> Result<(Vec<u8>, Option<String>), String> {
    let url = Url::parse(url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or(t!("图片地址无效", "The picture's address is not valid"))?;
    let client = if public(&url) {
        client_with(
            network,
            &url,
            public_redirects(),
            Some(Settled::looked_up(&url, None)),
        )?
    } else {
        client(network, &url)?
    };
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "image/*, */*;q=0.5")
        .send()
        .await
        .map_err(|error| describe(&error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(tf!(
            "服务器返回了 HTTP {status}",
            "The server returned HTTP {status}"
        ));
    }
    let kind = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .map(str::to_owned);
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| describe(&error))? {
        if body.len() + chunk.len() > PICTURE_BYTES {
            return Err(t!("图片超过 20 MB", "The picture is over 20 MB").into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, kind))
}

/// The body as text in the charset it is in: a byte-order mark's, else the one the
/// server names, else one a `<meta>` names near the start of the page, else UTF-8 (or,
/// when it is not valid UTF-8 and nothing was named, GBK, Big5, Shift-JIS, EUC-KR or
/// Windows-1252 if it reads as one of them).
fn body_text(body: &[u8], kind: &str) -> String {
    if let Some(rest) = body.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    for (mark, unit) in [
        (b"\xff\xfe", u16::from_le_bytes as fn([u8; 2]) -> u16),
        (b"\xfe\xff", u16::from_be_bytes),
    ] {
        if let Some(rest) = body.strip_prefix(mark) {
            let units = rest.as_chunks::<2>().0.iter().map(|&pair| unit(pair));
            return char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
        }
    }
    let named = charset_after(kind).or_else(|| {
        let head = String::from_utf8_lossy(&body[..body.len().min(1024)]).to_ascii_lowercase();
        head.contains("<meta")
            .then(|| charset_after(&head))
            .flatten()
    });
    if let Some(text) = named
        .as_deref()
        .and_then(|label| crate::platform::encoding::decode_labeled(body, label))
    {
        return text;
    }
    match std::str::from_utf8(body) {
        Ok(text) => text.to_owned(),
        Err(_) => named
            .is_none()
            .then(|| crate::platform::encoding::decode(body).map(|(text, _)| text))
            .flatten()
            .unwrap_or_else(|| String::from_utf8_lossy(body).into_owned()),
    }
}

/// The charset named by the first `charset=` in lower-case `text`.
fn charset_after(text: &str) -> Option<String> {
    let rest = &text[text.find("charset=")? + "charset=".len()..];
    let label: String = rest
        .trim_start_matches(['"', '\'', ' '])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        .collect();
    (!label.is_empty()).then_some(label)
}

fn looks_like_html(text: &str) -> bool {
    let head: String = text
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    head.contains("<html") || head.contains("<!doctype html")
}

/// Whether `url`, named as a host on the internet, leads to this computer or the local
/// network, as a name an office or an attacker points at a private address does. A name
/// that cannot be looked up now counts as on the internet, and its page is then read
/// only from there.
/// Names and the address each leads to, for tests to look up without the network.
#[cfg(test)]
pub(super) static TEST_HOSTS: std::sync::Mutex<Vec<(String, std::net::IpAddr)>> =
    std::sync::Mutex::new(Vec::new());

pub(crate) async fn leads_inside(url: &str) -> bool {
    let Some(url) = Url::parse(url.trim()).ok().filter(public) else {
        return false;
    };
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_owned();
    #[cfg(test)]
    if let Some((_, address)) = TEST_HOSTS
        .lock()
        .unwrap()
        .iter()
        .find(|(name, _)| *name == host)
    {
        return !public_address(*address);
    }
    let looked_up = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    match looked_up {
        Ok(Ok(addresses)) => addresses
            .into_iter()
            .any(|address| !public_address(address.ip())),
        _ => false,
    }
}

fn client(network: &NetworkSettings, url: &Url) -> Result<reqwest::Client, String> {
    client_with(network, url, reqwest::redirect::Policy::limited(5), None)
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
/// localhost, `.local`, `.lan`, `.internal` and other home or office names, private,
/// shared (CGNAT, as Tailscale uses), link-local, site-local and unique-local addresses,
/// IPv4 ones written as IPv6, names that spell a local address (as `10.0.0.1.nip.io`
/// does), and names without a dot are not.
pub(crate) fn public(url: &Url) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let Some(host) = url.host_str().filter(|host| !host.is_empty()) else {
        return false;
    };
    // `localhost.` is `localhost` to the resolver.
    let host = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    // Suffixes no one registers, which home routers and offices name their machines
    // under, and names whose every subdomain is this computer.
    const LOCAL: [&str; 13] = [
        "localhost",
        "local",
        "lan",
        "home",
        "home.arpa",
        "internal",
        "intranet",
        "corp",
        "localdomain",
        "private",
        "localtest.me",
        "lvh.me",
        "vcap.me",
    ];
    if host.is_empty()
        || LOCAL.iter().any(|suffix| {
            host == *suffix
                || host
                    .strip_suffix(suffix)
                    .is_some_and(|name| name.ends_with('.'))
        })
    {
        return false;
    }
    match host.parse::<IpAddr>() {
        Ok(ip) => public_address(ip),
        Err(_) => {
            // Services such as nip.io and sslip.io answer a name with the address in it,
            // as `10.0.0.1.nip.io` or `10-0-0-1.sslip.io`.
            let labels: Vec<&str> = host.split('.').collect();
            let spelled = labels
                .windows(4)
                .map(|four| four.join("."))
                .chain(labels.iter().map(|label| label.replace('-', ".")))
                .filter_map(|text| text.parse::<Ipv4Addr>().ok())
                .any(|ip| !public_v4(ip));
            host.contains('.') && !spelled
        }
    }
}

fn public_v4(ip: std::net::Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || first == 0
        || (first == 100 && second & 0xc0 == 64))
}

/// Whether an address is on the internet, not this computer or the local network.
fn public_address(ip: std::net::IpAddr) -> bool {
    let ip = match ip {
        std::net::IpAddr::V4(ip) => return public_v4(ip),
        std::net::IpAddr::V6(ip) => ip,
    };
    let segments = ip.segments();
    let first = segments[0];
    // Mapped (::ffff:a.b.c.d), compatible (::a.b.c.d) and NAT64 (64:ff9b::a.b.c.d)
    // addresses reach the IPv4 one in them.
    let nat64 = segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
    let [.., high, low] = segments;
    match ip
        .to_ipv4()
        .filter(|_| !ip.is_loopback() && !ip.is_unspecified())
    {
        Some(ip) => public_v4(ip),
        None if nat64 => public_v4(std::net::Ipv4Addr::from(
            (u32::from(high) << 16) | u32::from(low),
        )),
        None => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
                || first & 0xffc0 == 0xfec0)
        }
    }
}

/// Resolves names for a page on the internet read over a direct connection: a name it
/// redirects to must lead to the internet too, and its own keeps the kind of address it
/// first had, so a name that answered with a public address cannot answer with this
/// computer or the local network the next time (DNS rebinding).
#[derive(Clone)]
struct Settled {
    host: String,
    local: std::sync::Arc<std::sync::Mutex<Option<bool>>>,
}

impl Settled {
    fn new(url: &Url) -> Self {
        Self {
            host: url.host_str().unwrap_or_default().to_owned(),
            local: Default::default(),
        }
    }
    /// As `new`, for a name already looked up: one that led to the internet then may
    /// lead nowhere else now.
    fn looked_up(url: &Url, inside: Option<bool>) -> Self {
        let settled = Self::new(url);
        *settled.local.lock().unwrap_or_else(|e| e.into_inner()) = inside;
        settled
    }
    fn settle(&self, name: &str, addresses: &[std::net::SocketAddr]) -> Result<(), LocalAddress> {
        let local = addresses
            .iter()
            .any(|address| !public_address(address.ip()));
        if !name.eq_ignore_ascii_case(&self.host) {
            return if local { Err(LocalAddress) } else { Ok(()) };
        }
        let mut first = self.local.lock().unwrap_or_else(|e| e.into_inner());
        match *first {
            Some(false) if local => Err(LocalAddress),
            Some(_) => Ok(()),
            None => {
                *first = Some(local);
                Ok(())
            }
        }
    }
}

impl reqwest::dns::Resolve for Settled {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let settled = self.clone();
        Box::pin(async move {
            let addresses: Vec<std::net::SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            settled.settle(name.as_str(), &addresses)?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A name that leads to this computer or the local network where it may not.
#[derive(Debug)]
struct LocalAddress;

impl std::fmt::Display for LocalAddress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(t!(
            "网址解析到了本机或内网地址",
            "The address resolves to this computer or the local network"
        ))
    }
}

impl std::error::Error for LocalAddress {}

fn client_with(
    network: &NetworkSettings,
    url: &Url,
    redirects: reqwest::redirect::Policy,
    settled: Option<Settled>,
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
    // The proxy commands get, so a page a command can reach the tool reaches too.
    let proxies = match network.for_tools() {
        _ if loopback => None,
        ProxyMode::Auto => NetworkSettings::auto_proxies(),
        ProxyMode::Direct => None,
        ProxyMode::Custom => {
            network.validate()?;
            Some(vec![
                reqwest::Proxy::all(network.proxy_url.trim())
                    .map_err(|_| t!("代理地址无效", "The proxy URL is not valid"))?,
            ])
        }
    };
    let direct = proxies.is_none();
    builder = proxies
        .into_iter()
        .flatten()
        .fold(builder.no_proxy(), |builder, proxy| builder.proxy(proxy));
    // Through a proxy, the proxy resolves names, and where they lead cannot be told here.
    if let Some(settled) = settled.filter(|_| direct) {
        builder = builder.dns_resolver(std::sync::Arc::new(settled));
    }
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
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        if inner.is::<LocalAddress>() {
            return LocalAddress.to_string();
        }
        let text = inner.to_string().to_ascii_lowercase();
        if text.contains("certificate") || text.contains("unknownissuer") {
            return t!(
                "网站的证书不受信任。如果公司网络或代理会检查 HTTPS 流量，请在“设置 → 模型服务 → 网络代理 → 额外信任的根证书”中选择它的根证书",
                "The site's certificate is not trusted. If a company network or proxy inspects HTTPS traffic, choose its root certificate under Settings → Model services → Network proxy → Extra trusted root certificates"
            )
            .into();
        }
        cause = inner.source();
    }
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

/// The text of HTML that is not a web page, such as an EPUB chapter: as a page's, but
/// with only links to the web kept as links.
pub(crate) fn html_text(html: &str) -> String {
    convert(html, &Url::parse("file:///").expect("valid URL"))
}

/// The text from `start` on as a Markdown link to `href`, where it is one line.
fn close_link(out: &mut String, start: usize, href: &str) {
    // A block inside the link may have taken back spaces before it.
    let mut start = start.min(out.len());
    while !out.is_char_boundary(start) {
        start -= 1;
    }
    let text = out[start..].trim();
    if !text.is_empty() && !text.contains('\n') && text != href {
        let text = text.to_owned();
        out.truncate(start);
        out.push_str(&format!("[{text}]({href})"));
    }
}

/// The page title and its readable text; the `main` element, or else the longest
/// `article`, alone when it holds enough text to be the page's content.
pub(super) fn readable(html: &str, base: &Url) -> (String, String) {
    // ASCII lower case keeps every byte where it was.
    let lower = html.to_ascii_lowercase();
    let title = elements(html, &lower, "title")
        .first()
        .map(|t| decode(t.split_whitespace().collect::<Vec<_>>().join(" ").as_str()))
        .unwrap_or_default();
    for tag in ["main", "article"] {
        let longest = elements(html, &lower, tag)
            .into_iter()
            .map(|inner| convert(inner, base))
            .max_by_key(|text| text.chars().count());
        if let Some(text) = longest.filter(|text| text.chars().count() >= 200) {
            return (title, text);
        }
    }
    (title, convert(html, base))
}

/// The inside of each outermost `<tag …>…</tag>`, matched without regard to case, with
/// any of the same name inside it kept whole; one left open runs to the end.
fn elements<'a>(html: &'a str, lower: &str, tag: &str) -> Vec<&'a str> {
    let bytes = lower.as_bytes();
    let named_at = |at: usize| {
        lower[at..].starts_with(tag)
            && matches!(
                bytes.get(at + tag.len()),
                Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')
            )
    };
    let mut found = Vec::new();
    let (mut depth, mut start, mut at) = (0_usize, 0, 0);
    while let Some(next) = lower[at..].find('<') {
        let open = at + next;
        at = open + 1;
        if bytes.get(at) == Some(&b'/') && named_at(at + 1) {
            if depth == 1 {
                found.extend(html.get(start..open));
            }
            depth = depth.saturating_sub(1);
        } else if named_at(at) {
            let Some(end) = lower[at..].find('>') else {
                break;
            };
            if depth == 0 {
                start = at + end + 1;
            }
            depth += 1;
        }
    }
    if depth > 0 {
        found.extend(html.get(start..));
    }
    found
}

/// Elements whose content is text of their own, never markup: what is inside is passed
/// over whole, up to the tag that closes it.
const RAW_TEXT: [&str; 4] = ["script", "style", "iframe", "noscript"];

/// Where `needle`, in ASCII lower case, first appears in `text`, matched without regard
/// to case.
fn find_ignoring_case(text: &str, needle: &str) -> Option<usize> {
    text.as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn convert(html: &str, base: &Url) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut skipping: Option<String> = None;
    let mut preformatted = 0_usize;
    // Where each open link's text starts in `out`, and where it points.
    // Where the open link's text starts, and where it goes. Links do not nest: one
    // starting inside another closes it first, as a browser reads them.
    let mut link: Option<(usize, Option<String>)> = None;
    while !rest.is_empty() {
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        if rest.starts_with('<') {
            let (tag, after) = match parse_tag(rest) {
                Ok(parsed) => parsed,
                Err(Unparsed::NotATag) => {
                    if skipping.is_none() {
                        out.push('<');
                    }
                    rest = &rest[1..];
                    continue;
                }
                // As in a browser, a tag never closed takes the rest of the page with it.
                Err(Unparsed::Unterminated) => break,
            };
            rest = after;
            if !tag.closing && !tag.self_closing && RAW_TEXT.contains(&tag.name.as_str()) {
                // A script's `i<n` or `'it\'s'` is no markup to read tags in.
                let close = format!("</{}", tag.name);
                rest = find_ignoring_case(rest, &close)
                    .and_then(|at| rest[at..].find('>').map(|end| &rest[at + end + 1..]))
                    .unwrap_or("");
                continue;
            }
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
                    if let Some((start, Some(href))) = link.take() {
                        close_link(&mut out, start, &href);
                    }
                    let href = tag
                        .attribute("href")
                        .and_then(|href| base.join(&decode(href)).ok())
                        .filter(|url| matches!(url.scheme(), "http" | "https"))
                        .map(String::from);
                    link = Some((out.len(), href));
                }
                ("a", true) => {
                    if let Some((start, Some(href))) = link.take() {
                        close_link(&mut out, start, &href);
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

/// Why `<` starts no tag.
enum Unparsed {
    /// What follows is no tag name, so the `<` is text.
    NotATag,
    /// No `>` ends the tag anywhere after it.
    Unterminated,
}

/// A tag at the start of `text`, and the text after it.
fn parse_tag(text: &str) -> Result<(Tag, &str), Unparsed> {
    let inner = &text[1..];
    let closing = inner.starts_with('/');
    let inner = inner.strip_prefix('/').unwrap_or(inner);
    if inner.starts_with('!') || inner.starts_with('?') {
        let end = inner.find('>').ok_or(Unparsed::Unterminated)?;
        return Ok((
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
        return Err(Unparsed::NotATag);
    }
    let name_end = inner
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(inner.len());
    let name = inner[..name_end].to_ascii_lowercase();
    let end = name_end + tag_end(&inner[name_end..]).ok_or(Unparsed::Unterminated)?;
    let attributes = inner[name_end..end].to_owned();
    let self_closing = attributes.trim_end().ends_with('/')
        || matches!(
            name.as_str(),
            "br" | "hr" | "img" | "meta" | "link" | "input"
        );
    Ok((
        Tag {
            name,
            closing,
            self_closing,
            attributes,
        },
        &inner[end + 1..],
    ))
}

/// Where a tag's attributes end: the first `>` outside a quoted value. A quote opens a
/// value only after `=`, so the apostrophe in `<b>don't` is text; one left open for a
/// KiB, or to the end, is taken to be a stray mark, and the first `>` ends the tag.
fn tag_end(attributes: &str) -> Option<usize> {
    let mut quote: Option<(char, usize)> = None;
    let mut after_equals = false;
    for (index, c) in attributes.char_indices() {
        match quote {
            Some((open, _)) if c == open => {
                quote = None;
                after_equals = false;
            }
            Some((_, from)) if index - from > 1024 => return attributes.find('>'),
            Some(_) => {}
            None => match c {
                '>' => return Some(index),
                '"' | '\'' if after_equals => quote = Some((c, index)),
                '=' => after_equals = true,
                c if c.is_whitespace() => {}
                _ => after_equals = false,
            },
        }
    }
    quote.and_then(|_| attributes.find('>'))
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
