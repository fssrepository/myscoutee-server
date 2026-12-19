use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use myscoutee_base::domain::media::managed_image_set_group_key;
use std::collections::BTreeMap;

fn allowed(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "b"
            | "blockquote"
            | "br"
            | "caption"
            | "cite"
            | "code"
            | "col"
            | "colgroup"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "i"
            | "img"
            | "li"
            | "ol"
            | "p"
            | "pre"
            | "q"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "u"
            | "ul"
            | "section"
            | "article"
            | "figure"
            | "figcaption"
    )
}
fn block(tag: &str) -> bool {
    matches!(
        tag,
        "article"
            | "blockquote"
            | "br"
            | "caption"
            | "colgroup"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "figure"
            | "figcaption"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}
fn attribute(tag: &str, key: &str) -> bool {
    if key == "class" {
        return true;
    }
    match tag {
        "a" => matches!(key, "href" | "title" | "target" | "rel"),
        "blockquote" => matches!(key, "cite"),
        "col" => matches!(key, "span" | "width"),
        "colgroup" => matches!(key, "span" | "width"),
        "img" => matches!(key, "align" | "alt" | "height" | "src" | "title" | "width"),
        "ol" => matches!(key, "start" | "type"),
        "q" => matches!(key, "cite"),
        "table" => matches!(key, "summary" | "width"),
        "td" => matches!(key, "abbr" | "axis" | "colspan" | "rowspan" | "width"),
        "th" => matches!(
            key,
            "abbr" | "axis" | "colspan" | "rowspan" | "scope" | "width"
        ),
        "ul" => matches!(key, "type"),
        _ => false,
    }
}
fn valid_url(tag: &str, value: &str, help: bool) -> bool {
    let s = value.trim();
    if s.chars().any(|c| c.is_ascii_control()) {
        return false;
    }
    let Some(i) = s.find([':', '/', '?', '#']) else {
        return !help;
    };
    if s.as_bytes()[i] != b':' {
        return !help;
    }
    match s[..i].to_ascii_lowercase().as_str() {
        "http" | "https" => true,
        "ftp" | "mailto" => tag == "a",
        "data" => tag == "img",
        "blob" => help && tag == "img",
        _ => false,
    }
}
fn escape(out: &mut String, text: &str, attr: bool) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(c),
        }
    }
}

enum Step {
    Visit(Handle),
    Close(Handle, usize, usize),
}
pub(super) fn clean_html(raw: &str, removed: &BTreeMap<String, String>) -> (String, String) {
    clean_content_html(raw, removed, false)
}

// Help accepts editor blob URLs, without building an article excerpt.
pub fn clean_help_html(raw: &str) -> String {
    clean_content_html(raw, &BTreeMap::new(), true).0
}

fn clean_content_html(
    raw: &str,
    removed: &BTreeMap<String, String>,
    help: bool,
) -> (String, String) {
    let raw = raw.trim();
    if raw.is_empty() {
        return (String::new(), String::new());
    }
    let context = QualName::new(None, ns!(html), local_name!("body"));
    let tree = parse_fragment(RcDom::default(), Default::default(), context, vec![], true).one(raw);
    let mut out = String::with_capacity(raw.len());
    let mut plain = String::new();
    let mut stack = vec![Step::Visit(tree.document.clone())];
    while let Some(step) = stack.pop() {
        let node = match step {
            Step::Close(node, start, content) => {
                if let NodeData::Element { name, .. } = &node.data {
                    let tag = name.local.as_ref();
                    if tag == "figure" && !removed.is_empty() && out[content..].trim().is_empty() {
                        out.truncate(start);
                        continue;
                    }
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                    if !help && block(tag) {
                        plain.push(' ');
                    }
                }
                continue;
            }
            Step::Visit(n) => n,
        };
        match &node.data {
            NodeData::Document => {}
            NodeData::Text { contents } => {
                let text = contents.borrow();
                escape(&mut out, &text, false);
                if !help {
                    plain.push_str(&text);
                }
                continue;
            }
            NodeData::Element { name, attrs, .. } => {
                let tag = name.local.as_ref();
                if name.ns != ns!(html)
                    || matches!(tag, "script" | "style" | "template" | "noscript")
                {
                    continue;
                }
                if allowed(tag) {
                    let attrs = attrs.borrow();
                    if !removed.is_empty() && matches!(tag, "img" | "a") {
                        let field = if tag == "img" { "src" } else { "href" };
                        let url: &str = attrs
                            .iter()
                            .find(|a| &*a.name.local == field)
                            .map(|a| a.value.as_ref())
                            .unwrap_or_default();
                        if tag == "img" && url.trim().is_empty()
                            || managed_image_set_group_key(url)
                                .is_some_and(|group| removed.contains_key(&group))
                        {
                            continue;
                        }
                    }
                    if !help && block(tag) {
                        plain.push(' ');
                    }
                    let start = out.len();
                    out.push('<');
                    out.push_str(tag);
                    for a in attrs.iter() {
                        let key = a.name.local.as_ref();
                        if a.name.ns != ns!() || !attribute(tag, key) {
                            continue;
                        }
                        if matches!(key, "src" | "href" | "cite") && !valid_url(tag, &a.value, help)
                        {
                            continue;
                        }
                        out.push(' ');
                        out.push_str(key);
                        out.push_str("=\"");
                        escape(&mut out, &a.value, true);
                        out.push('"');
                    }
                    out.push('>');
                    if !matches!(tag, "img" | "br" | "col") {
                        stack.push(Step::Close(node.clone(), start, out.len()));
                    }
                }
            }
            _ => continue,
        }
        stack.extend(
            node.children
                .borrow()
                .iter()
                .rev()
                .cloned()
                .map(Step::Visit),
        );
    }
    (out.trim().to_owned(), plain)
}
