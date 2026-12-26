//! Block-style output: two-space indentation, 80 columns, plain scalars where they are safe.
//!
//! Lengths and positions count UTF-16 units, as the stored files were folded by JavaScript.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{Map, Seq, Yaml, parse};

const LINE_WIDTH: usize = 80;
const MIN_CONTENT_WIDTH: usize = 20;
const MIN_MULTI_LINE_LENGTH: usize = 40;
const INDENT: &str = "  ";
/// A longer implicit key would not be read back as one.
const MAX_IMPLICIT_KEY: usize = 1024;

/// Collections that occur more than once are written once and then referred to by alias.
pub fn stringify(value: &Yaml) -> String {
    let mut anchors = Anchors::default();
    anchors.visit(value);
    write_document(value, anchors)
}

/// Every occurrence of a shared collection is written out.
pub fn stringify_without_aliases(value: &Yaml) -> String {
    write_document(value, Anchors::default())
}

fn write_document(value: &Yaml, anchors: Anchors) -> String {
    let mut writer = Writer {
        anchors: anchors.names,
        written: HashSet::new(),
    };
    let mut context = Context::default();
    let mut text = writer.value(value, &mut context);
    text.push('\n');
    text
}

#[derive(Default)]
struct Anchors {
    seen: HashSet<usize>,
    names: HashMap<usize, String>,
}

fn identity(value: &Yaml) -> Option<usize> {
    match value {
        Yaml::Seq(seq) => Some(Rc::as_ptr(&seq.0) as usize),
        Yaml::Map(map) => Some(Rc::as_ptr(&map.0) as usize),
        _ => None,
    }
}

impl Anchors {
    fn visit(&mut self, value: &Yaml) {
        let Some(id) = identity(value) else { return };
        if !self.seen.insert(id) {
            let next = self.names.len() + 1;
            self.names.entry(id).or_insert_with(|| format!("a{next}"));
            return;
        }
        match value {
            Yaml::Seq(seq) => seq.items().iter().for_each(|item| self.visit(item)),
            Yaml::Map(map) => map.entries().iter().for_each(|(_, item)| self.visit(item)),
            _ => {}
        }
    }
}

#[derive(Clone, Default)]
struct Context {
    indent: String,
    /// The column the first line of a scalar starts at, when it does not start at `indent`.
    indent_at_start: Option<usize>,
    implicit_key: bool,
    force_block_indent: bool,
}

struct Writer {
    anchors: HashMap<usize, String>,
    written: HashSet<usize>,
}

impl Writer {
    fn value(&mut self, value: &Yaml, context: &mut Context) -> String {
        let anchor = identity(value).and_then(|id| Some((id, self.anchors.get(&id)?.clone())));
        let anchor = match anchor {
            Some((id, name)) if !self.written.insert(id) => return format!("*{name}"),
            Some((_, name)) => format!("&{name}"),
            None => String::new(),
        };
        if !anchor.is_empty() {
            context.indent_at_start =
                Some(context.indent_at_start.unwrap_or(0) + length(&anchor) + 1);
        }
        let text = match value {
            Yaml::Null => "null".to_owned(),
            Yaml::Bool(value) => value.to_string(),
            Yaml::Number(value) => number(*value),
            Yaml::String(text) => plain(text, context),
            Yaml::Seq(seq) => self.sequence(seq, context),
            Yaml::Map(map) => self.mapping(map, context),
        };
        if anchor.is_empty() {
            text
        } else if text.starts_with(['{', '[']) {
            format!("{anchor} {text}")
        } else {
            format!("{anchor}\n{}{text}", context.indent)
        }
    }

    fn sequence(&mut self, seq: &Seq, context: &Context) -> String {
        let mut inner = Context {
            indent: format!("{}{INDENT}", context.indent),
            ..context.clone()
        };
        let lines: Vec<String> = seq
            .items()
            .iter()
            .map(|item| format!("- {}", self.value(item, &mut inner)))
            .collect();
        if lines.is_empty() {
            return "[]".to_owned();
        }
        lines.join(&format!("\n{}", context.indent))
    }

    fn mapping(&mut self, map: &Map, context: &Context) -> String {
        let lines: Vec<String> = map
            .entries()
            .iter()
            .map(|(key, value)| self.pair(key, value, context))
            .collect();
        if lines.is_empty() {
            return "{}".to_owned();
        }
        lines.join(&format!("\n{}", context.indent))
    }

    fn pair(&mut self, key: &str, value: &Yaml, context: &Context) -> String {
        let mut inner = Context {
            indent: format!("{}{INDENT}", context.indent),
            implicit_key: true,
            ..context.clone()
        };
        let key = plain(key, &mut inner);
        let explicit = length(&key) > MAX_IMPLICIT_KEY;
        let key = if explicit {
            format!("? {key}\n{}:", context.indent)
        } else {
            format!("{key}:")
        };
        inner.implicit_key = false;
        let collection = matches!(value, Yaml::Seq(_) | Yaml::Map(_));
        if !explicit && !collection {
            inner.indent_at_start = Some(length(&key) + 1);
        }
        let aliased = identity(value).is_some_and(|id| self.written.contains(&id))
            && identity(value).is_some_and(|id| self.anchors.contains_key(&id));
        let text = self.value(value, &mut inner);
        let empty = match value {
            Yaml::Seq(seq) => seq.items().is_empty(),
            Yaml::Map(map) => map.is_empty(),
            _ => false,
        };
        let separator = if !explicit && collection && !aliased {
            let newline = text.find('\n');
            let props_line = text.starts_with('&')
                && newline.is_some_and(|newline| text.find(' ').is_none_or(|at| newline < at));
            if (newline.is_some() || !empty) && !props_line {
                format!("\n{}", inner.indent)
            } else {
                " ".to_owned()
            }
        } else if text.is_empty() || text.starts_with('\n') {
            String::new()
        } else {
            " ".to_owned()
        };
        format!("{key}{separator}{text}")
    }
}

fn length(text: &str) -> usize {
    tenkacloud_core::js::length(text)
}

/// `JSON.stringify` of a number, or YAML's names for the values JSON lacks.
pub(super) fn number(value: f64) -> String {
    if value.is_nan() {
        return ".nan".to_owned();
    }
    if value.is_infinite() {
        return if value < 0.0 { "-.inf" } else { ".inf" }.to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits = mantissa.replace('.', "");
    let count = digits.len() as i64;
    let point = exponent.parse::<i64>().unwrap_or(0) + 1;
    let zeros = |count: i64| "0".repeat(usize::try_from(count).unwrap_or(0));
    let text = if (count..=21).contains(&point) {
        format!("{digits}{}", zeros(point - count))
    } else if (1..=21).contains(&point) {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{whole}.{fraction}")
    } else if (-5..=0).contains(&point) {
        format!("0.{}{digits}", zeros(-point))
    } else {
        let sign = if point > 0 { '+' } else { '-' };
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        format!("{first}{dot}{rest}e{sign}{}", (point - 1).abs())
    };
    if value < 0.0 {
        format!("-{text}")
    } else {
        text
    }
}

/// Whether a line starts with something a reader takes for a document marker or directive.
fn contains_document_marker(text: &str) -> bool {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .any(|line| line.starts_with('%') || line.starts_with("---") || line.starts_with("..."))
}

fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

/// Whether `text` would be read as something other than this string if written plainly.
fn needs_quotes(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let Some((first, last)) = characters.first().zip(characters.last()) else {
        // The empty string is the plain form of null.
        return false;
    };
    let second = characters.get(1).copied();
    if "\n\t ,[]{}#&*!|>'\"%@`".contains(*first)
        || (matches!(first, '?' | '-') && second.is_none_or(is_space))
        || matches!(last, '\n' | '\t' | ' ' | ':')
    {
        return true;
    }
    characters.windows(2).any(|pair| {
        (matches!(pair[0], '\n' | ':') && is_space(pair[1]))
            || (is_space(pair[0]) && pair[1] == '\n')
            || (matches!(pair[0], '\n' | '\t' | ' ') && pair[1] == '#')
    })
}

fn is_control(character: char) -> bool {
    matches!(character, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

fn plain(text: &str, context: &mut Context) -> String {
    if text.contains(is_control) {
        return double_quoted(text, context);
    }
    let multi_line = text.contains('\n');
    if context.implicit_key && multi_line {
        return quoted(text, context);
    }
    if needs_quotes(text) {
        return if context.implicit_key || !multi_line {
            quoted(text, context)
        } else {
            block(text, context)
        };
    }
    if !context.implicit_key && multi_line {
        return block(text, context);
    }
    if contains_document_marker(text) {
        if context.indent.is_empty() {
            context.force_block_indent = true;
            return block(text, context);
        }
        if context.implicit_key && context.indent == INDENT {
            return quoted(text, context);
        }
    }
    if !matches!(parse::resolve_plain(text), Yaml::String(_)) {
        return quoted(text, context);
    }
    if context.implicit_key {
        return text.to_owned();
    }
    fold(text, &context.indent, Fold::Flow, context.indent_at_start).text
}

fn quoted(text: &str, context: &Context) -> String {
    if text.contains('"') && !text.contains('\'') {
        single_quoted(text, context)
    } else {
        double_quoted(text, context)
    }
}

/// Appends `suffix` to every run of newlines.
fn after_newlines(text: &str, suffix: &str, keep_last: bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        result.push(character);
        let run_ends = character == '\n' && characters.peek() != Some(&'\n');
        if run_ends && !(keep_last && characters.peek().is_none()) {
            result.push_str(suffix);
        }
    }
    result
}

fn quoted_indent(text: &str, context: &Context) -> String {
    if context.indent.is_empty() && contains_document_marker(text) {
        INDENT.to_owned()
    } else {
        context.indent.clone()
    }
}

fn single_quoted(text: &str, context: &Context) -> String {
    let characters: Vec<char> = text.chars().collect();
    let spaced_newline = characters.windows(2).any(|pair| {
        (is_space(pair[0]) && pair[1] == '\n') || (pair[0] == '\n' && is_space(pair[1]))
    });
    if (context.implicit_key && text.contains('\n')) || spaced_newline {
        return double_quoted(text, context);
    }
    let indent = quoted_indent(text, context);
    let escaped = text.replace('\'', "''");
    let result = format!(
        "'{}'",
        after_newlines(&escaped, &format!("\n{indent}"), false)
    );
    if context.implicit_key {
        return result;
    }
    fold(&result, &indent, Fold::Flow, context.indent_at_start).text
}

fn double_quoted(text: &str, context: &Context) -> String {
    let json: Vec<char> = serde_json::Value::from(text).to_string().chars().collect();
    let at = |index: usize| json.get(index).copied();
    let short = json.iter().map(|c| c.len_utf16()).sum::<usize>() < MIN_MULTI_LINE_LENGTH;
    let indent = quoted_indent(text, context);
    let mut result = String::with_capacity(json.len());
    let mut index = 0;
    while let Some(character) = at(index) {
        if character == ' ' && at(index + 1) == Some('\\') && at(index + 2) == Some('n') {
            // A space before a newline would be folded away.
            result.push_str("\\ ");
            index += 1;
        } else if character != '\\' {
            result.push(character);
            index += 1;
            continue;
        }
        match at(index + 1) {
            Some('u') => {
                let code: String = json[index + 2..index + 6].iter().collect();
                match code.as_str() {
                    "0000" => result.push_str("\\0"),
                    "0007" => result.push_str("\\a"),
                    "000b" => result.push_str("\\v"),
                    "001b" => result.push_str("\\e"),
                    // JSON escapes only control characters below U+0020 this way.
                    code => result.push_str(&format!("\\x{}", &code[2..])),
                }
                index += 6;
            }
            Some('n') if !context.implicit_key && at(index + 2) != Some('"') && !short => {
                // Folding removes the first newline.
                result.push_str("\n\n");
                while at(index + 2) == Some('\\')
                    && at(index + 3) == Some('n')
                    && at(index + 4) != Some('"')
                {
                    result.push('\n');
                    index += 2;
                }
                result.push_str(&indent);
                if at(index + 2) == Some(' ') {
                    result.push('\\');
                }
                index += 2;
            }
            next => {
                result.push('\\');
                result.extend(next);
                index += 2;
            }
        }
    }
    if context.implicit_key {
        return result;
    }
    fold(&result, &indent, Fold::Quoted, context.indent_at_start).text
}

fn line_over_limit(text: &str, indent: usize) -> bool {
    let limit = LINE_WIDTH - indent.min(LINE_WIDTH);
    text.split('\n').any(|line| length(line) > limit)
}

fn block(text: &str, context: &Context) -> String {
    let tail = text.trim_end_matches(is_space);
    if tail.len() < text.len() && tail.ends_with('\n') {
        return quoted(text, context);
    }
    let indent = if !context.indent.is_empty() {
        context.indent.clone()
    } else if context.force_block_indent || contains_document_marker(text) {
        INDENT.to_owned()
    } else {
        String::new()
    };
    let content = text.trim_end_matches(['\n', '\t', ' ']);
    let end = &text[content.len()..];
    let chomp = match end.find('\n') {
        None => "-",
        Some(at) if content.is_empty() || at != end.len() - 1 => "+",
        Some(_) => "",
    };
    let end = after_newlines(end.strip_suffix('\n').unwrap_or(end), &indent, true);
    let blank = content.len() - content.trim_start_matches(['\n', ' ']).len();
    let indicated = content[..blank].contains(' ');
    let start = content[..blank].rfind('\n').map_or(0, |at| at + 1);
    let (start, body) = content.split_at(start);
    let start = after_newlines(start, &indent, false);
    let size = match (indicated, indent.is_empty()) {
        (false, _) => "",
        (true, false) => "2",
        (true, true) => "1",
    };
    let header = format!("{size}{chomp}");
    if line_over_limit(text, indent.len()) {
        let folded = after_newlines(&foldable(body), &indent, false);
        let folded = fold(
            &format!("{start}{folded}{end}"),
            &indent,
            Fold::Block,
            Some(indent.len()),
        );
        if !folded.overflow {
            return format!(">{header}\n{indent}{}", folded.text);
        }
    }
    let body = after_newlines(body, &indent, false);
    format!("|{header}\n{indent}{start}{body}{end}")
}

/// Doubles the newlines folding removes, except around more-indented lines, which stay as they are.
fn foldable(text: &str) -> String {
    let mut spaced = Vec::with_capacity(text.len());
    let mut previous = None;
    for character in text.chars() {
        if character == '\n' && previous != Some('\n') {
            spaced.push('\n');
        }
        spaced.push(character);
        previous = Some(character);
    }
    let blank = |character: char| matches!(character, '\n' | '\t' | ' ');
    let line_end = |character: char| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let mut result = String::with_capacity(spaced.len());
    let mut index = 0;
    while let Some(character) = spaced.get(index).copied() {
        let line = if index == 0 && is_space(character) {
            index
        } else if character == '\n' && spaced.get(index + 1).copied().is_some_and(is_space) {
            index + 1
        } else {
            result.push(character);
            index += 1;
            continue;
        };
        let rest = &spaced[line..];
        let end = line + rest.iter().position(|c| line_end(*c)).unwrap_or(rest.len());
        result.extend(&spaced[line..end]);
        let rest = &spaced[end..];
        let run = rest.iter().position(|c| !blank(*c)).unwrap_or(rest.len());
        index = end;
        if run > 0 && rest[run - 1] == '\n' {
            result.extend(&rest[..run - 1]);
            index = end + run;
        }
    }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fold {
    Flow,
    Block,
    Quoted,
}

struct Folded {
    text: String,
    overflow: bool,
}

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const NEWLINE: u16 = b'\n' as u16;
const BACKSLASH: u16 = b'\\' as u16;

/// Keeps lines within the width, splitting only at single spaces unless the text is double-quoted.
fn fold(text: &str, indent: &str, mode: Fold, indent_at_start: Option<usize>) -> Folded {
    let units: Vec<u16> = text.encode_utf16().collect();
    let unchanged = |overflow| Folded {
        text: text.to_owned(),
        overflow,
    };
    let width = LINE_WIDTH as isize;
    let indented = indent.len() as isize;
    let step = (1 + MIN_CONTENT_WIDTH as isize).max(1 + width - indented);
    if units.len() as isize <= step {
        return unchanged(false);
    }
    let mut folds: Vec<usize> = Vec::new();
    let mut escaped: HashSet<usize> = HashSet::new();
    let mut end = width - indented;
    if let Some(start) = indent_at_start.map(|start| start as isize) {
        if start > width - MIN_CONTENT_WIDTH as isize {
            folds.push(0);
        } else {
            end = width - start;
        }
    }
    let at = |index: isize| {
        usize::try_from(index)
            .ok()
            .and_then(|index| units.get(index))
            .copied()
    };
    let mut split: Option<isize> = None;
    let mut previous: Option<u16> = None;
    let mut overflow = false;
    let (mut escape_start, mut escape_end) = (-1_isize, -1_isize);
    let mut index = -1_isize;
    if mode == Fold::Block {
        index = skip_more_indented(&at, index, indented);
        if index != -1 {
            end = index + step;
        }
    }
    loop {
        index += 1;
        let Some(mut unit) = at(index) else { break };
        if mode == Fold::Quoted && unit == BACKSLASH {
            escape_start = index;
            index += match at(index + 1).and_then(|unit| u8::try_from(unit).ok()) {
                Some(b'x') => 3,
                Some(b'u') => 5,
                Some(b'U') => 9,
                _ => 1,
            };
            escape_end = index;
        }
        if unit == NEWLINE {
            if mode == Fold::Block {
                index = skip_more_indented(&at, index, indented);
            }
            end = index + indented + step;
            split = None;
        } else {
            let blank = |unit: u16| matches!(unit, SPACE | TAB | NEWLINE);
            if unit == SPACE
                && previous.is_some_and(|unit| !blank(unit))
                && at(index + 1).is_some_and(|unit| !blank(unit))
            {
                split = Some(index);
            }
            if index >= end {
                if let Some(at) = split.take() {
                    folds.push(at as usize);
                    end = at + step;
                } else if mode == Fold::Quoted {
                    while matches!(previous, Some(SPACE | TAB)) {
                        previous = Some(unit);
                        index += 1;
                        overflow = true;
                        match at(index) {
                            Some(next) => unit = next,
                            None => break,
                        }
                    }
                    // Leaves room for the escaped newline without breaking an earlier escape.
                    let position = if index > escape_end + 1 {
                        index - 2
                    } else {
                        escape_start - 1
                    };
                    let Ok(fold) = usize::try_from(position) else {
                        return unchanged(overflow);
                    };
                    if !escaped.insert(fold) {
                        return unchanged(overflow);
                    }
                    folds.push(fold);
                    end = position + step;
                } else {
                    overflow = true;
                }
            }
        }
        previous = Some(unit);
    }
    if folds.is_empty() {
        return unchanged(overflow);
    }
    let slice = |from: usize, to: usize| {
        String::from_utf16_lossy(&units[from.min(units.len())..to.max(from).min(units.len())])
    };
    let mut result = slice(0, folds[0]);
    for (position, fold) in folds.iter().copied().enumerate() {
        let end = folds.get(position + 1).copied().unwrap_or(units.len());
        if fold == 0 {
            result = format!("\n{indent}{}", slice(0, end));
        } else {
            if mode == Fold::Quoted && escaped.contains(&fold) {
                result.push_str(&slice(fold, fold + 1));
                result.push('\\');
            }
            result.push_str(&format!("\n{indent}{}", slice(fold + 1, end)));
        }
    }
    Folded {
        text: result,
        overflow,
    }
}

/// `index + 1` starts a line; returns the last newline of the more-indented lines there.
fn skip_more_indented(at: &impl Fn(isize) -> Option<u16>, index: isize, indent: isize) -> isize {
    let mut index = index;
    let mut end = index;
    let mut start = index + 1;
    let mut unit = at(start);
    while matches!(unit, Some(SPACE | TAB)) {
        if index < start + indent {
            index += 1;
            unit = at(index);
        } else {
            loop {
                index += 1;
                unit = at(index);
                if matches!(unit, None | Some(NEWLINE)) {
                    break;
                }
            }
            end = index;
            start = index + 1;
            unit = at(start);
        }
    }
    end
}
