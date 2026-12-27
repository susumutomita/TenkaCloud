//! As much of CSS as it takes to leave rules out of a style sheet and to keep the others as they
//! were written.

use std::fmt::Write;

pub struct Declaration {
    pub property: String,
    pub value: String,
    text: String,
}

pub enum Node {
    Declaration(Declaration),
    Rule {
        selectors: Vec<String>,
        nodes: Vec<Node>,
    },
    At {
        name: String,
        params: String,
        /// Absent for one that ends with a semicolon.
        nodes: Option<Vec<Node>>,
    },
}

/// The length of the text up to the first of `ends` that is not in brackets or in quotes.
fn until(text: &str, ends: &[char]) -> usize {
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    text.find(|character| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match (character, quote) {
            ('\\', _) => escaped = true,
            (_, Some(open)) => quote = Some(open).filter(|open| *open != character),
            ('"' | '\'', None) => quote = Some(character),
            ('(' | '[', None) => depth += 1,
            (')' | ']', None) => depth = depth.saturating_sub(1),
            _ => return depth == 0 && ends.contains(&character),
        }
        false
    })
    .unwrap_or(text.len())
}

fn split_at_commas(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        let end = until(rest, &[',']);
        parts.push(rest[..end].trim().to_owned());
        match rest.get(end + 1..) {
            Some(next) => rest = next,
            None => return parts,
        }
    }
}

/// Reads up to the end of the text, or up to the bracket that closes a block.
fn nodes(rest: &mut &str) -> Result<Vec<Node>, String> {
    let mut found = Vec::new();
    loop {
        *rest = rest
            .trim_start_matches(|character: char| character == ';' || character.is_whitespace());
        if rest.is_empty() || rest.starts_with('}') {
            return Ok(found);
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let (_, after) = comment.split_once("*/").ok_or("A comment does not end.")?;
            *rest = after;
            continue;
        }
        let end = until(rest, &['{', ';', '}']);
        let (head, after) = rest.split_at(end);
        let head = head.trim();
        let block = after.starts_with('{');
        *rest = after;
        let mut inside = None;
        if block {
            *rest = &rest[1..];
            inside = Some(nodes(rest)?);
            *rest = rest.strip_prefix('}').ok_or("A block does not end.")?;
        }
        found.push(if let Some(rule) = head.strip_prefix('@') {
            let (name, params) = rule.split_once(char::is_whitespace).unwrap_or((rule, ""));
            Node::At {
                name: name.to_owned(),
                params: params.trim().to_owned(),
                nodes: inside,
            }
        } else if let Some(nodes) = inside {
            Node::Rule {
                selectors: split_at_commas(head),
                nodes,
            }
        } else {
            let (property, value) = head
                .split_once(':')
                .ok_or_else(|| format!("This is no declaration: {head}"))?;
            Node::Declaration(Declaration {
                property: property.trim().to_owned(),
                value: value.trim().to_owned(),
                text: head.to_owned(),
            })
        });
    }
}

pub fn parse(sheet: &str) -> Result<Vec<Node>, String> {
    let mut rest = sheet;
    let found = nodes(&mut rest)?;
    if rest.is_empty() {
        Ok(found)
    } else {
        Err("A block ends that did not begin.".to_owned())
    }
}

fn print_below(nodes: &[Node], indent: &str, text: &mut String) {
    let deeper = format!("{indent}  ");
    for node in nodes {
        let head = match node {
            Node::Declaration(declaration) => {
                let _ = writeln!(text, "{indent}{};", declaration.text);
                continue;
            }
            Node::Rule { selectors, .. } => selectors.join(", "),
            Node::At { name, params, .. } => format!("@{name} {params}"),
        };
        let (Node::Rule { nodes, .. }
        | Node::At {
            nodes: Some(nodes), ..
        }) = node
        else {
            let _ = writeln!(text, "{indent}{head};");
            continue;
        };
        let _ = writeln!(text, "{indent}{head} {{");
        print_below(nodes, &deeper, text);
        let _ = writeln!(text, "{indent}}}");
    }
}

pub fn print(nodes: &[Node]) -> String {
    let mut text = String::new();
    print_below(nodes, "", &mut text);
    text.truncate(text.trim_end().len());
    text
}
