//! Reads the drawings of the icons, which the package has as calls of React.

use std::collections::HashMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;

use crate::Built;

pub struct Element {
    tag: String,
    attributes: Vec<(String, String)>,
    children: Vec<Element>,
}

impl Element {
    /// As React writes it into a page.
    pub fn print(&self) -> Built<String> {
        let mut text = format!("<{}", self.tag);
        for (name, value) in &self.attributes {
            let name = match name.as_str() {
                "className" => "class",
                "clipPath" => "clip-path",
                "strokeDasharray" => "stroke-dasharray",
                "strokeDashoffset" => "stroke-dashoffset",
                "viewBox" | "pathLength" => name,
                plain if !plain.contains(char::is_uppercase) => plain,
                other => return Err(format!("An icon has an unknown attribute: {other}").into()),
            };
            if value.contains(['&', '<', '>', '"', '\'']) {
                return Err(format!("The attribute {name} of an icon has a mark in it.").into());
            }
            let _ = write!(text, r#" {name}="{value}""#);
        }
        text.push('>');
        for child in &self.children {
            text += &child.print()?;
        }
        let _ = write!(text, "</{}>", self.tag);
        Ok(text)
    }
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    /// Steps over a mark, if it comes next.
    fn over(&mut self, mark: &str) -> bool {
        self.rest = self.rest.trim_start();
        let after = self.rest.strip_prefix(mark);
        self.rest = after.unwrap_or(self.rest);
        after.is_some()
    }

    fn expect(&mut self, mark: &str) -> Built<()> {
        if self.over(mark) {
            return Ok(());
        }
        let here: String = self.rest.chars().take(40).collect();
        Err(format!("The icons have an unknown form: {mark} is missing before {here}").into())
    }

    fn text(&mut self) -> Built<String> {
        let mut texts = serde_json::Deserializer::from_str(self.rest).into_iter();
        let text = texts.next().ok_or("The icons end too early.")??;
        self.rest = &self.rest[texts.byte_offset()..];
        Ok(text)
    }

    /// The name of a member, with or without quotes.
    fn name(&mut self) -> Built<String> {
        self.rest = self.rest.trim_start();
        let name = if self.rest.starts_with('"') {
            self.text()?
        } else {
            let end = self
                .rest
                .find(|character: char| !character.is_ascii_alphanumeric());
            let (name, after) = self.rest.split_at(end.unwrap_or(self.rest.len()));
            self.rest = after;
            name.to_owned()
        };
        self.expect(":")?;
        Ok(name)
    }

    fn element(&mut self) -> Built<Element> {
        self.expect("React.createElement(")?;
        let tag = self.text()?;
        self.expect(",")?;
        let mut attributes = Vec::new();
        if !self.over("null") {
            self.expect("{")?;
            while !self.over("}") {
                let name = self.name()?;
                self.rest = self.rest.trim_start();
                attributes.push((name, self.text()?));
                self.over(",");
            }
        }
        let mut children = Vec::new();
        while self.over(",") {
            children.push(self.element()?);
        }
        self.expect(")")?;
        Ok(Element {
            tag,
            attributes,
            children,
        })
    }
}

/// The drawings by the names that Rust has for them.
pub fn read(file: &Path) -> Built<HashMap<String, Element>> {
    let source = fs::read_to_string(file)?;
    let (_, icons) = source
        .split_once("const icons = {")
        .ok_or("The icons have an unknown form.")?;
    let mut reader = Reader { rest: icons };
    let mut found = HashMap::new();
    while !reader.over("}") {
        let name = super::constant_name(&reader.name()?);
        found.insert(name, reader.element()?);
        reader.over(",");
    }
    Ok(found)
}
