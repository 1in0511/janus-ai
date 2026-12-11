//! Reading the pages a message links to, in chats without a workspace. The pages go
//! along with the message as text attachments, so any model can use them, and the
//! message is sent once they are read.
use super::JanusApp;
use crate::{
    agent::Event,
    domain::attachment::{Attachment, MAX_ATTACHMENTS},
    storage::attachments::{self, Repository},
    workspace::tools::{Page, read_page},
};
use reqwest::Url;
use std::{net::IpAddr, time::Duration};

/// Pages read for one message at most.
const MAX_LINKS: usize = 3;
/// How long one page may take.
const TIMEOUT: Duration = Duration::from_secs(20);

impl JanusApp {
    /// Starts reading the pages `text` links to when the chat at `index` sends them
    /// along. Returns whether it did; the message then waits for them.
    pub(super) fn read_links(&mut self, index: usize, text: &str) -> bool {
        let chat = &self.state.chats[index];
        if chat.workspace.is_some() || !self.state.settings.preferences.read_links {
            return false;
        }
        let read = self.links_read.get(&chat.id);
        let room = MAX_ATTACHMENTS.saturating_sub(chat.draft_attachments.len());
        let links: Vec<String> = links(text)
            .into_iter()
            .filter(|link| !read.is_some_and(|read| read.contains(link)))
            .take(room)
            .collect();
        if links.is_empty() {
            return false;
        }
        let id = chat.id;
        self.attachments_loading.insert(id);
        self.links_reading.insert(id, text.to_owned());
        let network = self.state.settings.network.clone();
        let database = self
            .store
            .as_ref()
            .map(|store| store.path.clone())
            .unwrap_or_else(crate::storage::Store::default_path);
        let emit = self.emit.clone();
        std::thread::spawn(move || {
            let pages = crate::agent::run_request(async {
                let mut reads = tokio::task::JoinSet::new();
                for (order, link) in links.iter().cloned().enumerate() {
                    let network = network.clone();
                    reads.spawn(async move {
                        let page = tokio::time::timeout(TIMEOUT, read_page(&network, &link))
                            .await
                            .unwrap_or_else(|_| {
                                Err(t!("读取超时", "It took too long to read").into())
                            });
                        (order, page)
                    });
                }
                let mut pages: Vec<_> = reads.join_all().await;
                pages.sort_by_key(|(order, _)| *order);
                Ok(pages)
            })
            .unwrap_or_default();
            let repository = Repository::new(&database);
            let mut added = Vec::new();
            let mut failed = Vec::new();
            for (order, page) in pages {
                let host = host(&links[order]);
                let attachment = page.and_then(|page| {
                    if page.text.trim().is_empty() {
                        return Err(
                            t!("页面没有可读的文字", "The page has no readable text").into()
                        );
                    }
                    repository.add_bytes(&file_name(&page, &host), document(&page).as_bytes())
                });
                match attachment {
                    Ok(attachment) => added.push(attachment),
                    Err(error) => failed.push(format!("{host}: {error}")),
                }
            }
            emit(Event::LinksRead {
                chat: id,
                links,
                added,
                failed,
            });
        });
        true
    }

    /// Adds the pages read for chat `id` to its message, and sends it if it is still the
    /// one on screen and unchanged.
    pub(super) fn links_read(
        &mut self,
        id: u64,
        links: Vec<String>,
        added: Vec<Attachment>,
        failed: Vec<String>,
    ) {
        self.attachments_loading.remove(&id);
        let pending = self.links_reading.remove(&id);
        self.links_read.entry(id).or_default().extend(links);
        let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) else {
            discard(&added);
            return;
        };
        let refused = attachments::check_count(&chat.draft_attachments, &added).err();
        if refused.is_some() {
            discard(&added);
        } else if !added.is_empty() {
            chat.draft_attachments.extend(added);
            chat.touch();
            self.dirty = true;
        }
        let draft = chat.draft.clone();
        if let Some(error) = refused {
            self.show_toast(error, true);
        }
        if !failed.is_empty() {
            self.show_toast(
                tf!(
                    "有链接没能读取，消息照常发送。{}",
                    "Some links could not be read; the message is sent without them. {}",
                    failed.join("; ")
                ),
                false,
            );
        }
        if self.state.selected == Some(id) && pending.as_deref() == Some(draft.as_str()) {
            self.start(draft);
        }
    }
}

fn discard(added: &[Attachment]) {
    for attachment in added {
        if let Some(path) = &attachment.path {
            let _ = std::fs::remove_file(path.as_ref());
        }
    }
}

/// The http(s) links in `text` outside code, in order and without repeats, that lead
/// off this computer and its network; at most `MAX_LINKS`.
pub(super) fn links(text: &str) -> Vec<String> {
    let prose = prose(text);
    let mut found: Vec<String> = Vec::new();
    let mut rest = prose.as_str();
    while let Some(start) = scheme(rest) {
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '<' | '>' | '"' | '\'' | '`' | '\u{3000}'..='\u{303f}')
                    || matches!(c, '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}')
            })
            .unwrap_or(tail.len());
        rest = &tail[end..];
        let link = trim(&tail[..end]);
        if found.iter().any(|seen| seen == link) {
            continue;
        }
        if Url::parse(link).is_ok_and(|url| remote(&url)) {
            found.push(link.to_owned());
            if found.len() == MAX_LINKS {
                break;
            }
        }
    }
    found
}

/// `text` with code spans and fenced blocks blanked out: a link in code is code.
fn prose(text: &str) -> String {
    let mut prose = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.lines() {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced {
            let mut code = false;
            for c in line.chars() {
                if c == '`' {
                    code = !code;
                }
                prose.push(if code || c == '`' { ' ' } else { c });
            }
        }
        prose.push('\n');
    }
    prose
}

/// Where the next link starts: an http(s) scheme not glued to a word before it.
fn scheme(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(offset) = text[from..].find("http") {
        let start = from + offset;
        let after = &text[start..];
        let glued = text[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        if !glued && (after.starts_with("http://") || after.starts_with("https://")) {
            return Some(start);
        }
        from = start + 4;
    }
    None
}

/// Leaves off the punctuation that ends the sentence rather than the link, and a
/// closing bracket the link did not open.
fn trim(mut link: &str) -> &str {
    loop {
        let trimmed = link.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
        let trimmed = match trimmed.chars().next_back() {
            Some(close @ (')' | ']')) => {
                let open = if close == ')' { '(' } else { '[' };
                if trimmed.matches(open).count() < trimmed.matches(close).count() {
                    &trimmed[..trimmed.len() - 1]
                } else {
                    trimmed
                }
            }
            _ => trimmed,
        };
        if trimmed.len() == link.len() {
            return link;
        }
        link = trimmed;
    }
}

/// Whether `url` leads somewhere other than this computer or its private network: a
/// local address in a message is usually being talked about, not shared.
fn remote(url: &Url) -> bool {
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

fn host(link: &str) -> String {
    Url::parse(link)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| link.to_owned())
}

/// The page's title, or else its host, as a file name.
fn file_name(page: &Page, host: &str) -> String {
    let title: String = page
        .title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut name: String = if title.is_empty() { host } else { &title }
        .chars()
        .take(60)
        .collect();
    name.truncate(name.trim_end_matches('.').len());
    format!("{name}.md")
}

/// The page as the model reads it: where it came from, then its text.
fn document(page: &Page) -> String {
    let mut document = String::new();
    if !page.title.is_empty() {
        document.push_str(&format!("# {}\n\n", page.title));
    }
    document.push_str(&format!("Source: {}\n\n{}\n", page.url, page.text.trim()));
    if page.more {
        document.push_str("\n(The page goes on; this is its beginning.)\n");
    }
    document
}

#[cfg(test)]
mod tests;
