//! A field for source code: it indents, comments and keeps the indentation of a new line.

use std::ops::Range;

use leptos::ev::KeyboardEvent;
use leptos::html;
use leptos::prelude::*;

use crate::cloudscape as cs;
use crate::parts::{classes, named};

const INDENT: &str = "    ";

/// What a key does to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Indent,
    Outdent,
    Comment,
    NewLine,
}

fn edit(key: &str, shift: bool, command: bool) -> Option<Edit> {
    match key {
        "Tab" if shift => Some(Edit::Outdent),
        "Tab" => Some(Edit::Indent),
        "/" if command => Some(Edit::Comment),
        "Enter" if !shift && !command => Some(Edit::NewLine),
        _ => None,
    }
}

/// How far a line is indented, in bytes.
fn indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

impl Edit {
    /// The text after the edit, and what is selected in it.
    fn apply(self, text: &str, selected: Range<usize>) -> (String, Range<usize>) {
        let first = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
        let last = text[selected.end..]
            .find('\n')
            .map_or(text.len(), |at| selected.end + at);
        let insert = |added: &str| {
            let mut out = text.to_owned();
            out.replace_range(selected.clone(), added);
            let caret = selected.start + added.len();
            (out, caret..caret)
        };
        match self {
            Self::NewLine => {
                let before = &text[first..selected.start];
                let deeper = if before.trim_end().ends_with(':') {
                    INDENT
                } else {
                    ""
                };
                insert(&format!("\n{}{deeper}", &before[..indentation(before)]))
            }
            Self::Indent if !text[selected.clone()].contains('\n') => insert(INDENT),
            Self::Indent => change(text, first..selected.end, &selected, |line| {
                format!("{INDENT}{line}")
            }),
            Self::Outdent => change(text, first..last, &selected, |line| {
                let removed = indentation(line).min(INDENT.len());
                // An indentation can be made of wider spaces too.
                let removed = (0..=removed).rev().find(|at| line.is_char_boundary(*at));
                line[removed.unwrap_or(0)..].to_owned()
            }),
            Self::Comment => {
                let lines = || text[first..last].split('\n');
                let filled = || lines().filter(|line| !line.trim().is_empty());
                let commented = filled().all(|line| line.trim_start().starts_with('#'));
                let column = filled().map(indentation).min().unwrap_or(0);
                change(text, first..last, &selected, |line| {
                    if line.trim().is_empty() {
                        line.to_owned()
                    } else if commented {
                        let (before, after) = line.split_once('#').unwrap_or((line, ""));
                        format!("{before}{}", after.strip_prefix(' ').unwrap_or(after))
                    } else {
                        let (before, after) = line.split_at(column);
                        format!("{before}# {after}")
                    }
                })
            }
        }
    }
}

/// Changes each line, and moves the selection along with them.
fn change(
    text: &str,
    lines: Range<usize>,
    selected: &Range<usize>,
    change: impl Fn(&str) -> String,
) -> (String, Range<usize>) {
    let before = &text[lines.clone()];
    let changed: Vec<String> = before.split('\n').map(change).collect();
    let grown = |old: usize, new: usize| new.wrapping_sub(old);
    let first = before.split('\n').next().unwrap_or_default().len();
    let first = grown(first, changed.first().map_or(first, String::len));
    let changed = changed.join("\n");
    let total = grown(before.len(), changed.len());
    let mut out = text.to_owned();
    out.replace_range(lines.clone(), &changed);
    let moved = |at: usize, by: usize| {
        let at = at.wrapping_add(by);
        // A caret in front of what was removed would end up on the line before.
        if at > out.len() {
            lines.start
        } else {
            at.max(lines.start)
        }
    };
    let start = moved(selected.start, first);
    let end = moved(selected.end, total).max(start);
    (out, start..end)
}

/// A browser counts in UTF-16.
fn bytes(text: &str, units: u32) -> usize {
    let mut left = units as usize;
    for (at, character) in text.char_indices() {
        if left == 0 {
            return at;
        }
        left = left.saturating_sub(character.len_utf16());
    }
    text.len()
}

fn units(text: &str, bytes: usize) -> u32 {
    let count = text[..bytes].encode_utf16().count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The tabulator indents here. Escape gives it back once, so that a keyboard can leave.
#[component]
pub fn Editor(
    #[prop(into)] text: Signal<String>,
    #[prop(into)] change: Callback<String>,
    #[prop(default = 16)] rows: u32,
    #[prop(optional, into)] off: Signal<bool>,
) -> impl IntoView {
    let field = NodeRef::<html::Textarea>::new();
    let leaves = StoredValue::new(false);
    let press = move |event: KeyboardEvent| {
        let key = event.key();
        if key == "Escape" {
            leaves.set_value(true);
            return;
        }
        let leaves_now = leaves.get_value();
        leaves.set_value(false);
        let command = event.ctrl_key() || event.meta_key();
        let Some(edit) = edit(&key, event.shift_key(), command) else {
            return;
        };
        if event.is_composing() || (leaves_now && key == "Tab") {
            return;
        }
        let Some(field) = field.get_untracked() else {
            return;
        };
        event.prevent_default();
        let before = field.value();
        let at = |units: Option<u32>| bytes(&before, units.unwrap_or(0));
        let start = at(field.selection_start().ok().flatten());
        let end = at(field.selection_end().ok().flatten()).max(start);
        let (after, selected) = edit.apply(&before, start..end);
        field.set_value(&after);
        let (start, end) = (units(&after, selected.start), units(&after, selected.end));
        let _ = field.set_selection_range(start, end);
        change.run(after);
    };
    let (id, about) = named();
    view! {
        <span class="area">
            <textarea
                node_ref=field
                class=classes([
                    cs::textarea::TEXTAREA,
                    cs::textarea::TEXTAREA_RESIZE_BOTH,
                    "code",
                ])
                id=id
                rows=rows
                aria-describedby=about
                autocapitalize="off"
                autocomplete="off"
                spellcheck="false"
                disabled=off
                prop:value=text
                on:input=move |event| change.run(event_target_value(&event))
                on:keydown=press
            ></textarea>
        </span>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks both ends of what is selected, or the caret.
    fn edited(edit: Edit, marked: &str) -> String {
        let (before, rest) = marked.split_once('|').expect("a mark");
        let (inside, after) = rest.split_once('|').unwrap_or(("", rest));
        let text = [before, inside, after].concat();
        let selected = before.len()..before.len() + inside.len();
        let (mut text, selected) = edit.apply(&text, selected);
        if !selected.is_empty() {
            text.insert(selected.end, '|');
        }
        text.insert(selected.start, '|');
        text
    }

    #[test]
    fn indents_the_caret_or_every_selected_line() {
        assert_eq!(edited(Edit::Indent, "a|b"), "a    |b");
        assert_eq!(edited(Edit::Indent, "a|b|c"), "a    |c");
        assert_eq!(edited(Edit::Indent, "a\nb|b\nc|c"), "a\n    b|b\n    c|c");
        assert_eq!(edited(Edit::Outdent, "      a|b\n  c|"), "  a|b\nc|");
        assert_eq!(edited(Edit::Outdent, "x\n  |  a"), "x\n|a");
    }

    #[test]
    fn comments_out_and_back() {
        let plain = "|def f():\n\n    return 1|";
        let commented = "# |def f():\n\n#     return 1|";
        assert_eq!(edited(Edit::Comment, plain), commented);
        assert_eq!(edited(Edit::Comment, "  #a|\n  # b"), "  a|\n  # b");
        assert_eq!(edited(Edit::Comment, "|\n"), "|\n");
    }

    #[test]
    fn keeps_the_indentation_of_a_new_line() {
        assert_eq!(edited(Edit::NewLine, "  a|"), "  a\n  |");
        assert_eq!(edited(Edit::NewLine, "  if a: |"), "  if a: \n      |");
        assert_eq!(edited(Edit::NewLine, "a|b|c"), "a\n|c");
    }

    #[test]
    fn counts_like_a_browser() {
        let text = "あ😀b";
        assert_eq!(bytes(text, 3), "あ😀".len());
        assert_eq!(units(text, "あ😀".len()), 3);
        assert_eq!(bytes(text, 99), text.len());
    }
}
