//! Texts of problems and organizers, written in Markdown. Nothing in them can add anything to
//! the page but text, tables, links and pictures of the page's own server.

use leptos::prelude::*;
use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

fn escaped(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('"', "&quot;");
    text.replace('<', "&lt;").replace('>', "&gt;")
}

/// `javascript:` and everything else that is not plainly a place is no link.
fn is_place(address: &str) -> bool {
    let start = address.to_ascii_lowercase();
    ["https:", "http:", "mailto:", "#", "/", "./", "../", "?"]
        .iter()
        .any(|begin| start.starts_with(begin))
}

/// A picture of another server would tell it who reads the text.
fn is_own(address: &str) -> bool {
    let scheme = address.split(['/', '?', '#']).next().unwrap_or_default();
    !address.trim_start().starts_with("//") && !scheme.contains(':')
}

fn anchor(address: &str) -> String {
    let address = escaped(address);
    format!(r#"<a href="{address}" rel="noreferrer noopener">"#)
}

/// The tags that people write by hand in a text.
fn simple_tag(tag: &str) -> Option<&str> {
    let name = tag
        .strip_prefix('<')?
        .strip_suffix('>')?
        .trim_end_matches([' ', '/']);
    let known = ["br", "b", "strong", "i", "em", "u", "s", "del", "code"];
    known
        .contains(&name.trim_start_matches('/'))
        .then_some(name)
}

/// Turns `https://…` in a text into a link.
fn with_links<'a>(text: CowStr<'a>, out: &mut Vec<Event<'a>>) {
    let mut rest = &*text;
    while let Some(at) = rest.find("https://").or_else(|| rest.find("http://")) {
        let (before, from) = rest.split_at(at);
        let end = from
            .find(|letter: char| !letter.is_ascii_graphic() || "<>\"'`)]}".contains(letter))
            .unwrap_or(from.len());
        let address = from[..end].trim_end_matches(['.', ',', ':', ';', '!', '?']);
        if address.ends_with("//") {
            break;
        }
        out.push(Event::Text(crate::i18n::keep_units(before).into()));
        out.push(Event::Html(anchor(address).into()));
        out.push(Event::Text(address.to_owned().into()));
        out.push(Event::Html("</a>".into()));
        rest = &from[address.len()..];
    }
    out.push(Event::Text(crate::i18n::keep_units(rest).into()));
}

pub fn to_html(source: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut events = Vec::new();
    let mut linked = Vec::new();
    let mut in_code = false;
    let mut hidden_picture = false;
    for event in Parser::new_ext(source, options) {
        if hidden_picture && !matches!(event, Event::End(TagEnd::Image)) {
            continue;
        }
        match event {
            Event::Html(text) | Event::InlineHtml(text) => match simple_tag(text.trim()) {
                Some(name) => events.push(Event::Html(format!("<{name}>").into())),
                None => events.push(Event::Text(text)),
            },
            Event::Start(Tag::Link { dest_url, .. }) => {
                let place = is_place(&dest_url);
                linked.push(place);
                if place {
                    events.push(Event::Html(anchor(&dest_url).into()));
                }
            }
            Event::End(TagEnd::Link) => {
                if linked.pop() == Some(true) {
                    events.push(Event::Html("</a>".into()));
                }
            }
            Event::Start(Tag::Image { ref dest_url, .. }) if !is_own(dest_url) => {
                hidden_picture = true;
            }
            Event::End(TagEnd::Image) if hidden_picture => hidden_picture = false,
            Event::Start(Tag::CodeBlock(_)) => {
                in_code = true;
                events.push(event);
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                events.push(event);
            }
            Event::Text(text) if !in_code && linked.is_empty() => with_links(text, &mut events),
            event => events.push(event),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

#[component]
pub fn Markdown(#[prop(into)] source: String) -> impl IntoView {
    view! { <div class="markdown" inner_html=to_html(&source)></div> }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_people_use() {
        let html =
            to_html("# A\n\n| a | b |\n|---|---|\n| `x` | ~~y~~ |\n\n```sh\nls <dir>\n```\n");
        assert!(html.contains("<h1>A</h1>"), "{html}");
        assert!(
            html.contains("<td><code>x</code></td><td><del>y</del></td>"),
            "{html}"
        );
        assert!(
            html.contains(r#"<code class="language-sh">ls &lt;dir&gt;"#),
            "{html}"
        );
        assert_eq!(to_html("one<br/>two"), "<p>one<br>two</p>\n");
        assert_eq!(
            to_html("全部で 100 点、`2 つ`"),
            "<p>全部で 100\u{a0}点、<code>2 つ</code></p>\n"
        );
    }

    #[test]
    fn links_only_to_places() {
        let rel = r#"rel="noreferrer noopener""#;
        let html = to_html("[a](https://example.test/?a=1&b=\"2) [b](JavaScript:alert(1))");
        let link = format!("<a href=\"https://example.test/?a=1&amp;b=&quot;2\" {rel}>a</a>");
        assert_eq!(html, format!("<p>{link} b</p>\n"));
        assert_eq!(
            to_html("See https://example.test/a."),
            format!(
                "<p>See <a href=\"https://example.test/a\" {rel}>https://example.test/a</a>.</p>\n"
            )
        );
        assert_eq!(
            to_html("[x](/a)"),
            format!("<p><a href=\"/a\" {rel}>x</a></p>\n")
        );
        assert!(!to_html("[x](data:text/html,1)").contains("href"));
    }

    #[test]
    fn shows_tags_as_text() {
        for (source, forbidden) in [
            ("<script>alert(1)</script>", "<script"),
            ("a <img src=x onerror=alert(1)>", "<img"),
            ("<b onclick=alert(1)>x</b>", "<b onclick"),
            ("<iframe src=/a></iframe>", "<iframe"),
            ("<svg/onload=alert(1)>", "<svg"),
        ] {
            let html = to_html(source);
            assert!(!html.contains(forbidden), "{html}");
        }
        assert!(to_html("Use <prefix> here").contains("&lt;prefix&gt;"));
    }

    #[test]
    fn shows_only_pictures_of_its_own_server() {
        assert!(to_html("![a](./a.png)").contains(r#"<img src="./a.png" alt="a""#));
        for source in [
            "![a](https://x.test/a.png)",
            "![a](//x.test/a)",
            "![a](data:image/png,1)",
        ] {
            assert_eq!(to_html(source), "<p></p>\n");
        }
    }
}
