//! Event notes as plain text. Google descriptions, and some EventKit notes, are HTML:
//! `<br>`, `<p>`, `<b>`, anchors, entities. [`plain`] turns notes that look like HTML into
//! the text they show; other notes are returned as they are.
//!
//! Only the views use it: meeting detection gets the raw notes.

use std::borrow::Cow;

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Tags whose presence makes notes HTML.
const KNOWN_TAGS: &[&str] = &[
    "a", "b", "br", "div", "i", "li", "ol", "p", "span", "u", "ul",
];

/// Tags whose content starts and ends a line.
const BLOCK_TAGS: &[&str] = &[
    "blockquote",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "ol",
    "p",
    "tr",
    "ul",
];

/// Tags dropped with their content.
const DROPPED_TAGS: &[&str] = &["head", "script", "style", "template"];

/// The longest notes parsed as HTML. The parser's scope checks walk the open elements, so
/// deeply nested tags cost time quadratic in their depth; Google caps a description at 8 KB.
pub const MAX_HTML: usize = 32 * 1024;

/// `notes` as plain text. Notes that look like HTML (see [`looks_like_html`]) get a line
/// break for each `<br>` and around each `<p>`, `<div>` and `<li>`, each anchor as its text
/// followed by its http, https or `mailto:` href in parentheses when that differs from the
/// text, every other tag dropped (`<script>` and `<style>` with their content), entities
/// decoded and runs of blank lines collapsed. Other notes, and notes over [`MAX_HTML`] bytes,
/// come back unchanged.
pub fn plain(notes: &str) -> Cow<'_, str> {
    if notes.len() > MAX_HTML || !looks_like_html(notes) {
        return Cow::Borrowed(notes);
    }
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(notes);
    Cow::Owned(tidy(&text_of(&dom.document)))
}

/// Whether `notes` has a known tag ([`KNOWN_TAGS`], any case, opening or closing): its name
/// followed by `>`, `/`, or whitespace and a `>` on the same line before any other `<`.
/// So `a < b and c > d` and `x <bold claim` stay text.
pub fn looks_like_html(notes: &str) -> bool {
    notes.match_indices('<').any(|(at, _)| {
        let rest = &notes[at + 1..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let name_len = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(name_len);
        if !KNOWN_TAGS.iter().any(|t| t.eq_ignore_ascii_case(name)) {
            return false;
        }
        match after.chars().next() {
            Some('>' | '/') => true,
            Some(c) if c.is_whitespace() => {
                let end = after.find(['<', '>', '\n']);
                end.is_some_and(|e| after[e..].starts_with('>'))
            }
            _ => false,
        }
    })
}

enum Step {
    Enter(Handle),
    /// The end of a block: a line break.
    EndBlock,
    /// The end of an anchor whose text starts at `start` in the output.
    EndAnchor {
        start: usize,
        href: Option<String>,
    },
}

/// The text under `root`. Walked with a stack: feed text is untrusted, and deep nesting
/// must not overflow the thread's stack.
fn text_of(root: &Handle) -> String {
    let mut out = String::new();
    let mut steps = vec![Step::Enter(root.clone())];
    let push_children = |steps: &mut Vec<Step>, node: &Handle| {
        steps.extend(
            node.children
                .borrow()
                .iter()
                .rev()
                .cloned()
                .map(Step::Enter),
        );
    };
    while let Some(step) = steps.pop() {
        match step {
            Step::Enter(node) => match &node.data {
                NodeData::Document => push_children(&mut steps, &node),
                NodeData::Text { contents } => out.push_str(&contents.borrow()),
                NodeData::Element { name, attrs, .. } => {
                    let tag: &str = &name.local;
                    if DROPPED_TAGS.contains(&tag) {
                        continue;
                    }
                    if tag == "br" {
                        out.push('\n');
                    } else if BLOCK_TAGS.contains(&tag) {
                        new_line(&mut out);
                        steps.push(Step::EndBlock);
                    } else if tag == "a" {
                        let href = attrs
                            .borrow()
                            .iter()
                            .find(|a| &*a.name.local == "href")
                            .map(|a| a.value.trim().to_owned());
                        steps.push(Step::EndAnchor {
                            start: out.len(),
                            href,
                        });
                    }
                    push_children(&mut steps, &node);
                }
                _ => {}
            },
            Step::EndBlock => new_line(&mut out),
            Step::EndAnchor { start, href } => {
                let Some(href) = href.filter(|h| shown_href(h)) else {
                    continue;
                };
                let text = out[start..].trim();
                if text.is_empty() {
                    out.truncate(start);
                    out.push_str(&href);
                } else if text.trim_end_matches('/') != href.trim_end_matches('/') {
                    out.truncate(start + out[start..].trim_end().len());
                    out.push_str(" (");
                    out.push_str(&href);
                    out.push(')');
                }
            }
        }
    }
    out
}

/// Whether an anchor's href is shown: http, https and `mailto:` only.
fn shown_href(href: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|scheme| {
        href.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    })
}

fn new_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Lines trimmed (HTML indentation means nothing), no-break spaces as spaces, at most one
/// blank line in a row, none at the ends.
fn tidy(text: &str) -> String {
    let text = text.replace('\u{a0}', " ");
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() && lines.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{MAX_HTML, looks_like_html, plain};

    #[test]
    fn google_description_reads_as_lines() {
        let notes = "<p>Agenda:</p><b>Launcher</b>, part 2<br>Bring the numbers<br/><br/>\
                     <br><br>Join: <a href=\"https://meet.google.com/abc-defg-hij\">\
                     https://meet.google.com/abc-defg-hij</a><br>";
        assert_eq!(
            plain(notes),
            "Agenda:\nLauncher, part 2\nBring the numbers\n\n\
             Join: https://meet.google.com/abc-defg-hij"
        );
    }

    #[test]
    fn anchor_text_then_a_different_href() {
        assert_eq!(
            plain("See <a href=\"https://e.com/doc?a=1&amp;b=2\">the doc </a>now"),
            "See the doc (https://e.com/doc?a=1&b=2)now"
        );
        assert_eq!(
            plain("<a href=\"MAILTO:me@example.com\">me@example.com</a>"),
            "me@example.com (MAILTO:me@example.com)"
        );
        // An href equal to the text but for a trailing slash is not repeated.
        assert_eq!(
            plain("<a href=\"https://e.com/\">https://e.com</a>"),
            "https://e.com"
        );
        // An empty anchor shows its href; other schemes are never shown.
        assert_eq!(plain("<a href=\"https://e.com\"></a>"), "https://e.com");
        assert_eq!(
            plain("<a href=\"javascript:alert(1)\">click</a><br><a href=\"ftp://x\"></a>"),
            "click"
        );
    }

    #[test]
    fn plain_text_is_unchanged() {
        for notes in [
            "a < b and c > d",
            "x <bold claim\nand > that",
            "1 <a\n> 2",
            "Q&amp;A at <noon>",
            "  indented\n\n\n\nkept  ",
            "<img src=x>",
        ] {
            assert!(!looks_like_html(notes), "{notes}");
            assert_eq!(plain(notes), notes);
        }
    }

    #[test]
    fn known_tags_in_any_form() {
        for notes in [
            "a<BR>b",
            "a<br/>b",
            "a<br />b",
            "<P dir=\"ltr\">a</P>",
            "</b>",
        ] {
            assert!(looks_like_html(notes), "{notes}");
        }
    }

    #[test]
    fn entities_are_decoded_once() {
        assert_eq!(
            plain(
                "<b>Q&amp;A</b> &lt;b&gt; &quot;x&quot; &#39;y&#39; a&nbsp;b &#8212; &#x41; &amp;lt;"
            ),
            "Q&A <b> \"x\" 'y' a b \u{2014} A &lt;"
        );
    }

    #[test]
    fn blocks_break_lines_and_blank_runs_collapse() {
        assert_eq!(
            plain("Intro<ul><li>one</li><li>two</li></ul>Outro<div>a</div><div>b</div>"),
            "Intro\none\ntwo\nOutro\na\nb"
        );
        assert_eq!(plain("<p>a</p>\n\n\n<p> </p>\n\n<p>b</p>"), "a\n\nb");
    }

    #[test]
    fn scripts_and_styles_are_dropped() {
        assert_eq!(
            plain("<b>Hi</b><script>alert(1)</script><style>b{}</style> there"),
            "Hi there"
        );
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let notes = format!("{}deep", "<b>".repeat(MAX_HTML / 3 - 2));
        assert!(notes.len() <= MAX_HTML);
        assert_eq!(plain(&notes), "deep");
    }

    #[test]
    fn long_notes_are_not_parsed() {
        let notes = format!("<br>{}", "x".repeat(MAX_HTML));
        assert_eq!(plain(&notes), notes);
    }
}
