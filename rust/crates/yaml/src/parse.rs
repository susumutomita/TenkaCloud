//! A node tree with source positions, and its conversion to values.

use std::borrow::Cow;
use std::collections::HashMap;

use saphyr_parser::{Event, Parser, ScalarStyle, Tag};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{Map, Seq, Yaml};

/// Deeper nesting than any reviewed Compose file; bounds every later recursion.
const MAX_DEPTH: usize = 128;
/// Expanded alias uses one document may reach before it is treated as an expansion attack.
const MAX_ALIAS_COUNT: usize = 100;
const MERGE_KEY: &str = "<<";

pub type NodeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    SingleQuoted,
    DoubleQuoted,
    Block,
}

#[derive(Debug, Clone)]
pub enum NodeKind {
    Scalar { value: Yaml, style: Style },
    Seq(Vec<NodeId>),
    Map(Vec<(NodeId, NodeId)>),
    Alias(NodeId),
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    /// Byte range of a scalar's own text, quotes included.
    pub range: (usize, usize),
    anchored: bool,
}

#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
    root: Option<NodeId>,
}

impl Document {
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }
    /// The node an alias stands for, or the node itself.
    pub fn resolve(&self, id: NodeId) -> NodeId {
        match self.nodes[id].kind {
            NodeKind::Alias(target) => target,
            _ => id,
        }
    }
    /// The value node of `key` in a mapping node; `<<` finds a merge key.
    pub fn get(&self, map: NodeId, key: &str) -> Option<NodeId> {
        let NodeKind::Map(entries) = &self.nodes[map].kind else {
            return None;
        };
        let named = |(name, _): &&(NodeId, NodeId)| self.key(*name).is_some_and(|name| name == key);
        entries.iter().find(named).map(|(_, value)| *value)
    }

    /// A key as JavaScript spells it as an object property.
    fn key(&self, id: NodeId) -> Option<Cow<'_, str>> {
        match &self.nodes[id].kind {
            NodeKind::Scalar { value, .. } => match value {
                Yaml::String(text) => Some(Cow::Borrowed(text)),
                Yaml::Bool(value) => Some(Cow::Borrowed(if *value { "true" } else { "false" })),
                Yaml::Number(value) => Some(Cow::Owned(super::stringify::number(*value))),
                _ => None,
            },
            _ => None,
        }
    }

    fn is_merge(&self, key: NodeId) -> bool {
        matches!(
            &self.nodes[key].kind,
            NodeKind::Scalar { value: Yaml::String(text), style: Style::Plain } if text == MERGE_KEY
        )
    }

    /// The document's value with merge keys applied; aliases share their collection.
    pub fn value(&self) -> Result<Yaml> {
        let mut conversion = Conversion {
            document: self,
            anchors: HashMap::new(),
        };
        self.root.map_or(Ok(Yaml::Null), |id| conversion.value(id))
    }
}

struct Anchor {
    value: Yaml,
    uses: usize,
    weight: usize,
}

struct Conversion<'a> {
    document: &'a Document,
    anchors: HashMap<NodeId, Anchor>,
}

impl Conversion<'_> {
    fn value(&mut self, id: NodeId) -> Result<Yaml> {
        let node = self.document.node(id);
        let value = match &node.kind {
            NodeKind::Scalar { value, .. } => value.clone(),
            NodeKind::Seq(items) => {
                let items = items.iter().map(|item| self.value(*item));
                Yaml::Seq(items.collect::<Result<Seq>>()?)
            }
            NodeKind::Map(entries) => Yaml::Map(self.map(entries)?),
            NodeKind::Alias(target) => return self.alias(*target),
        };
        if node.anchored {
            let anchor = Anchor {
                value: value.clone(),
                uses: 1,
                weight: 0,
            };
            self.anchors.insert(id, anchor);
        }
        Ok(value)
    }

    fn map(&mut self, entries: &[(NodeId, NodeId)]) -> Result<Map> {
        let map = Map::default();
        for (key, value) in entries {
            if self.document.is_merge(*key) {
                self.merge(&map, *value)?;
            } else if let Some(name) = self.document.key(*key) {
                let value = self.value(*value)?;
                map.set(name, value);
            }
        }
        Ok(map)
    }

    fn merge(&mut self, map: &Map, source: NodeId) -> Result<()> {
        let source = self.document.resolve(source);
        let sources = match &self.document.node(source).kind {
            NodeKind::Seq(items) => items.clone(),
            _ => vec![source],
        };
        for source in sources {
            let source = self.document.resolve(source);
            let NodeKind::Map(entries) = &self.document.node(source).kind else {
                fail!("Merge sources must be maps or map aliases");
            };
            for (key, value) in self.map(entries)?.entries() {
                if !map.has(&key) {
                    map.set(key, value);
                }
            }
        }
        Ok(())
    }

    fn alias(&mut self, target: NodeId) -> Result<Yaml> {
        if !self.anchors.contains_key(&target) {
            self.value(target)?;
        }
        let uses = match self.anchors.get_mut(&target) {
            Some(anchor) => {
                anchor.uses += 1;
                anchor.uses
            }
            None => fail!("Unresolved alias in Compose YAML."),
        };
        let known = self.anchors.get(&target).map_or(0, |anchor| anchor.weight);
        let weight = if known == 0 {
            self.weight(target)
        } else {
            known
        };
        if uses * weight > MAX_ALIAS_COUNT {
            fail!("Excessive alias count indicates a resource exhaustion attack");
        }
        let Some(anchor) = self.anchors.get_mut(&target) else {
            fail!("Unresolved alias in Compose YAML.");
        };
        anchor.weight = weight;
        Ok(anchor.value.clone())
    }

    /// How many values one use of this node stands for, following nested aliases.
    fn weight(&self, id: NodeId) -> usize {
        match &self.document.node(id).kind {
            NodeKind::Scalar { .. } => 1,
            NodeKind::Alias(target) => {
                let anchor = self.anchors.get(target);
                anchor.map_or(0, |anchor| anchor.uses * anchor.weight)
            }
            NodeKind::Seq(items) => items.iter().map(|id| self.weight(*id)).max().unwrap_or(0),
            NodeKind::Map(entries) => entries
                .iter()
                .map(|(key, value)| self.weight(*key).max(self.weight(*value)))
                .max()
                .unwrap_or(0),
        }
    }
}

/// Where a node's own text starts, after its anchor and tag.
struct Position {
    line: usize,
    /// In bytes, which equals characters inside indentation.
    column: usize,
    flow: bool,
}

struct Open {
    id: NodeId,
    items: Vec<NodeId>,
    map: bool,
    /// Whether this is a `[...]` or `{...}`, or inside one.
    flow: bool,
    /// The column of the innermost block collection.
    column: Option<usize>,
    line: usize,
}

struct Builder {
    nodes: Vec<Node>,
    anchors: HashMap<usize, NodeId>,
    open: Vec<Open>,
    root: Option<NodeId>,
}

impl Builder {
    fn add(&mut self, kind: NodeKind, anchor: usize, range: (usize, usize)) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            range,
            anchored: anchor > 0,
        });
        if anchor > 0 {
            self.anchors.insert(anchor, id);
        }
        id
    }
    fn place(&mut self, id: NodeId) {
        match self.open.last_mut() {
            Some(open) => open.items.push(id),
            None => self.root = Some(id),
        }
    }
    /// A flow collection's later lines must stay indented inside the block that contains it.
    fn check_indent(&self, at: &Position) -> Result<()> {
        let Some(open) = self.open.last().filter(|open| open.flow) else {
            return Ok(());
        };
        if at.line > open.line && open.column.is_some_and(|column| at.column <= column) {
            fail!("Flow collections in a block collection must be sufficiently indented.");
        }
        Ok(())
    }
    /// The same rule for the later lines of one scalar.
    fn check_scalar_indent(&self, text: &str) -> Result<()> {
        let open = self.open.last().filter(|open| open.flow);
        let column = open.and_then(|open| open.column);
        let shallow = |line: &str| {
            let content = line.trim_start_matches(' ');
            !content.trim().is_empty() && column.is_some_and(|at| line.len() - content.len() <= at)
        };
        if text.lines().skip(1).any(shallow) {
            fail!("Flow collections in a block collection must be sufficiently indented.");
        }
        Ok(())
    }
    fn start(&mut self, map: bool, anchor: usize, at: &Position) -> Result<()> {
        if self.open.len() == MAX_DEPTH {
            fail!("Compose YAML is nested too deeply.");
        }
        let id = self.add(NodeKind::Seq(Vec::new()), anchor, (0, 0));
        self.place(id);
        let parent = self.open.last();
        let flow = at.flow || parent.is_some_and(|parent| parent.flow);
        let column = if flow {
            parent.and_then(|parent| parent.column)
        } else {
            Some(at.column)
        };
        self.open.push(Open {
            id,
            items: Vec::new(),
            map,
            flow,
            column,
            line: at.line,
        });
        Ok(())
    }
    fn end(&mut self) -> Result<()> {
        let Some(open) = self.open.pop() else {
            fail!("Compose YAML ends a collection it did not start.");
        };
        self.nodes[open.id].kind = if open.map {
            let pairs = open.items.as_chunks::<2>().0;
            NodeKind::Map(pairs.iter().map(|[key, value]| (*key, *value)).collect())
        } else {
            NodeKind::Seq(open.items)
        };
        Ok(())
    }
    fn alias(&mut self, anchor: usize) -> Result<()> {
        let Some(target) = self.anchors.get(&anchor).copied() else {
            fail!("Unresolved alias in Compose YAML.");
        };
        if self.open.iter().any(|open| open.id == target) {
            fail!("Compose YAML contains an alias to its own parent.");
        }
        let id = self.add(NodeKind::Alias(target), 0, (0, 0));
        self.place(id);
        Ok(())
    }
}

/// Skips an anchor and a tag, which the parser counts as part of their node.
fn content_start(text: &str, start: usize, end: usize) -> Result<usize> {
    let mut at = start;
    loop {
        let rest = &text[at..];
        if rest.starts_with(['&', '!']) {
            let length = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if rest[..length].contains(['[', '{', '"', '\'']) {
                fail!("Tags and anchors must be separated from the next token by white space.");
            }
            at += length;
        } else if at > start && rest.starts_with(char::is_whitespace) {
            at += rest.len() - rest.trim_start().len();
        } else if at > start && rest.starts_with('#') {
            at += rest.find('\n').unwrap_or(rest.len());
        } else {
            return Ok(at.min(end.max(start)));
        }
    }
}

/// The length of a scalar without the space and comment the parser counts as part of it.
fn scalar_length(text: &str, style: Style) -> usize {
    let bytes = text.as_bytes();
    let mut at = 1;
    match style {
        Style::DoubleQuoted => {
            while bytes.get(at).is_some_and(|byte| *byte != b'"') {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            (at + 1).min(text.len())
        }
        Style::SingleQuoted => {
            while bytes.get(at) != Some(&b'\'') || bytes.get(at + 1) == Some(&b'\'') {
                if at >= bytes.len() {
                    return bytes.len();
                }
                at += if bytes[at] == b'\'' { 2 } else { 1 };
            }
            at + 1
        }
        Style::Plain => {
            let comment = text
                .match_indices('#')
                .map(|(at, _)| at)
                .find(|at| text[..*at].ends_with(char::is_whitespace));
            text[..comment.unwrap_or(text.len())].trim_end().len()
        }
        Style::Block => text.len(),
    }
}

/// Parses one YAML 1.2 document. Anything a reviewed Compose file has no use for is refused:
/// directives, several documents, custom tags, duplicate or non-scalar keys and cyclic aliases.
pub fn parse(text: &str) -> Result<Document> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lead = text.len() - body.len();
    if body.lines().any(|line| line.starts_with('%')) {
        fail!("Compose YAML must not contain directives.");
    }
    let mut content = body.lines().map(str::trim_end);
    if content.find(|line| !line.is_empty() && !line.starts_with('#')) == Some("...") {
        fail!("Source contains multiple documents.");
    }
    if body.replace("\r\n", "\n").contains('\r') {
        fail!("Compose YAML must not contain bare carriage returns.");
    }
    let mut offsets: Vec<usize> = body.char_indices().map(|(at, _)| at + lead).collect();
    offsets.push(text.len());
    let byte = |index: usize| offsets.get(index).copied().unwrap_or(text.len());
    let mut builder = Builder {
        nodes: Vec::new(),
        anchors: HashMap::new(),
        open: Vec::new(),
        root: None,
    };
    let mut documents = 0;
    let mut parser = Parser::new_from_str(body);
    while let Some(event) = parser.next_event() {
        let (event, span) = event.map_err(|error| {
            tenkacloud_core::error::Fault::internal(format!("Invalid Compose YAML: {error}"))
        })?;
        let end = byte(span.end.index());
        let start = content_start(text, byte(span.start.index()), end)?;
        let (before, after) = text.split_at(start);
        let gap = &before[before.trim_end_matches([' ', '\t']).len()..];
        if gap.contains('\t') && !after.trim().is_empty() {
            fail!("Compose YAML must not separate values with tabs.");
        }
        let at = Position {
            line: before.matches('\n').count(),
            column: start - before.rfind('\n').map_or(0, |at| at + 1),
            flow: after.starts_with(['[', '{']),
        };
        if !matches!(event, Event::DocumentEnd | Event::StreamEnd) {
            builder.check_indent(&at)?;
        }
        match event {
            Event::DocumentStart(_) => {
                documents += 1;
                if documents > 1 {
                    fail!("Source contains multiple documents.");
                }
            }
            Event::Scalar(value, style, anchor, tag) => {
                let style = match style {
                    ScalarStyle::Plain => Style::Plain,
                    ScalarStyle::SingleQuoted => Style::SingleQuoted,
                    ScalarStyle::DoubleQuoted => Style::DoubleQuoted,
                    ScalarStyle::Literal | ScalarStyle::Folded => Style::Block,
                };
                if style == Style::Plain && value.starts_with(['|', '>', '%', '@', '`']) {
                    fail!("Plain value cannot start with an indicator character.");
                }
                let value = scalar(&value, style, tag.as_deref())?;
                builder.check_scalar_indent(&text[start..end])?;
                let range = (start, start + scalar_length(&text[start..end], style));
                let id = builder.add(NodeKind::Scalar { value, style }, anchor, range);
                builder.place(id);
            }
            Event::SequenceStart(anchor, tag) => {
                collection_tag(tag.as_deref(), "seq")?;
                builder.start(false, anchor, &at)?;
            }
            Event::MappingStart(anchor, tag) => {
                collection_tag(tag.as_deref(), "map")?;
                builder.start(true, anchor, &at)?;
            }
            Event::SequenceEnd | Event::MappingEnd => builder.end()?,
            Event::Alias(anchor) => builder.alias(anchor)?,
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
        }
    }
    let document = Document {
        nodes: builder.nodes,
        root: builder.root,
    };
    check_keys(&document)?;
    Ok(document)
}

fn check_keys(document: &Document) -> Result<()> {
    for node in &document.nodes {
        let NodeKind::Map(entries) = &node.kind else {
            continue;
        };
        let mut seen = std::collections::HashSet::new();
        for (key, _) in entries {
            let Some(name) = document.key(*key) else {
                fail!("Compose mapping keys must be plain scalars.");
            };
            if !seen.insert(name.clone()) {
                fail!("Map keys must be unique: {name}");
            }
        }
    }
    Ok(())
}

fn collection_tag(tag: Option<&Tag>, expected: &str) -> Result<()> {
    match tag {
        None => Ok(()),
        Some(tag) if non_specific(tag) => Ok(()),
        Some(tag) if tag.is_yaml_core_schema() && tag.suffix == expected => Ok(()),
        Some(tag) => fail!("Unresolved tag: {tag}"),
    }
}

fn non_specific(tag: &Tag) -> bool {
    (tag.handle.is_empty() && tag.suffix == "!") || (tag.handle == "!" && tag.suffix.is_empty())
}

fn scalar(text: &str, style: Style, tag: Option<&Tag>) -> Result<Yaml> {
    let Some(tag) = tag else {
        return Ok(match style {
            Style::Plain => resolve_plain(text),
            _ => Yaml::from(text),
        });
    };
    if non_specific(tag) || (tag.is_yaml_core_schema() && tag.suffix == "str") {
        return Ok(Yaml::from(text));
    }
    let value = resolve_plain(text);
    let matches = tag.is_yaml_core_schema()
        && match value {
            Yaml::Null => tag.suffix == "null",
            Yaml::Bool(_) => tag.suffix == "bool",
            Yaml::Number(_) => tag.suffix == if is_integer(text) { "int" } else { "float" },
            _ => false,
        };
    if !matches {
        fail!("Unresolved tag: {tag}");
    }
    Ok(value)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn unsigned(text: &str) -> &str {
    text.strip_prefix(['-', '+']).unwrap_or(text)
}

fn prefixed(text: &str, prefix: &str, radix: u32) -> Option<f64> {
    let digits = text.strip_prefix(prefix).filter(|text| !text.is_empty())?;
    digits.chars().try_fold(0.0, |value, digit| {
        Some(value * f64::from(radix) + f64::from(digit.to_digit(radix)?))
    })
}

fn is_integer(text: &str) -> bool {
    digits(unsigned(text))
        || prefixed(text, "0o", 8)
            .or(prefixed(text, "0x", 16))
            .is_some()
}

fn is_float(text: &str) -> bool {
    let text = unsigned(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let mantissa = match mantissa.split_once('.') {
        Some(("", fraction)) => digits(fraction),
        Some((whole, fraction)) => digits(whole) && (fraction.is_empty() || digits(fraction)),
        None => digits(mantissa),
    };
    mantissa && exponent.is_none_or(|exponent| digits(unsigned(exponent)))
}

/// The value of an untagged plain scalar in the YAML 1.2 core schema.
pub(super) fn resolve_plain(text: &str) -> Yaml {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Yaml::Null,
        "true" | "True" | "TRUE" => return Yaml::Bool(true),
        "false" | "False" | "FALSE" => return Yaml::Bool(false),
        ".nan" | ".NaN" | ".NAN" => return Yaml::Number(f64::NAN),
        _ => {}
    }
    if matches!(unsigned(text), ".inf" | ".Inf" | ".INF") {
        let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
        return Yaml::Number(sign * f64::INFINITY);
    }
    if let Some(value) = prefixed(text, "0o", 8).or_else(|| prefixed(text, "0x", 16)) {
        return Yaml::Number(value);
    }
    if is_float(text)
        && let Ok(value) = text.parse()
    {
        return Yaml::Number(value);
    }
    Yaml::from(text)
}
