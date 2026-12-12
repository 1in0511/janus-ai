use pulldown_cmark::{Event, Tag, TagEnd};

pub(super) struct Node<'a> {
    pub(super) event: Event<'a>,
    pub(super) offset: usize,
    pub(super) children: Vec<Node<'a>>,
    pub(super) details: Option<super::details::Details>,
}

pub(super) fn text(nodes: &[Node<'_>]) -> String {
    let mut result = String::new();
    for node in nodes {
        match &node.event {
            Event::Text(value)
            | Event::Code(value)
            | Event::InlineMath(value)
            | Event::DisplayMath(value)
            | Event::Html(value) => result.push_str(value),
            Event::SoftBreak | Event::HardBreak => result.push('\n'),
            _ => result.push_str(&text(&node.children)),
        }
    }
    result
}

/// Containers nest at most this deep. A deeper one keeps its own kind but holds only its
/// text, so a reply nested thousands of levels deep (quotes, lists, emphasis) still
/// renders instead of overflowing the stack in the recursive passes over the tree, and a
/// chat that holds it can still be opened.
const MAX_DEPTH: usize = 32;

pub(super) fn parse<'a>(events: &[(Event<'a>, usize)], index: &mut usize) -> Vec<Node<'a>> {
    nest(events, index, 0)
}

fn nest<'a>(events: &[(Event<'a>, usize)], index: &mut usize, depth: usize) -> Vec<Node<'a>> {
    let mut nodes = Vec::new();
    while let Some((event, offset)) = events.get(*index) {
        *index += 1;
        if matches!(event, Event::End(_)) {
            break;
        }
        let (event, children) = match event {
            Event::Start(_) if depth < MAX_DEPTH => (event.clone(), nest(events, index, depth + 1)),
            Event::Start(tag) => {
                let text = vec![Node {
                    event: Event::Text(flatten(events, index).into()),
                    offset: *offset,
                    children: Vec::new(),
                    details: None,
                }];
                // Inline markup keeps its kind; a block becomes a paragraph of its text,
                // which a list, a quote or a table shows where its children would be.
                let inline = matches!(
                    tag,
                    Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. }
                );
                let event = if inline {
                    event.clone()
                } else {
                    Event::Start(Tag::Paragraph)
                };
                (event, text)
            }
            _ => (event.clone(), Vec::new()),
        };
        nodes.push(Node {
            event,
            offset: *offset,
            children,
            details: None,
        });
    }
    nodes
}

/// The text of the container just started, up to and including its end, one line per
/// block inside it.
fn flatten(events: &[(Event<'_>, usize)], index: &mut usize) -> String {
    let mut text = String::new();
    let mut open = 1;
    while let Some((event, _)) = events.get(*index) {
        *index += 1;
        // Each block inside starts and ends a line of its own.
        let block = match event {
            Event::Start(tag) => {
                open += 1;
                !matches!(
                    tag,
                    Tag::Emphasis
                        | Tag::Strong
                        | Tag::Strikethrough
                        | Tag::Link { .. }
                        | Tag::Image { .. }
                )
            }
            Event::End(end) => {
                open -= 1;
                if open == 0 {
                    break;
                }
                !matches!(
                    end,
                    TagEnd::Emphasis
                        | TagEnd::Strong
                        | TagEnd::Strikethrough
                        | TagEnd::Link
                        | TagEnd::Image
                )
            }
            _ => false,
        };
        if block && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        match event {
            Event::Text(value)
            | Event::Code(value)
            | Event::InlineMath(value)
            | Event::DisplayMath(value)
            | Event::Html(value)
            | Event::InlineHtml(value) => text.push_str(value),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            _ => {}
        }
    }
    text.truncate(text.trim_end().len());
    text
}
