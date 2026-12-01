use pulldown_cmark::Event;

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

pub(super) fn parse<'a>(events: &[(Event<'a>, usize)], index: &mut usize) -> Vec<Node<'a>> {
    let mut nodes = Vec::new();
    while let Some((event, offset)) = events.get(*index) {
        *index += 1;
        if matches!(event, Event::End(_)) {
            break;
        }
        let children = if matches!(event, Event::Start(_)) {
            parse(events, index)
        } else {
            Vec::new()
        };
        nodes.push(Node {
            event: event.clone(),
            offset: *offset,
            children,
            details: None,
        });
    }
    nodes
}
