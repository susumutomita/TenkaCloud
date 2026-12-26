//! A report as a page and as Markdown. Both say the same, and nothing in them is taken as markup.

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Text(String),
    /// A name from the machine.
    Code(String),
}

impl Cell {
    pub fn text(text: impl ToString) -> Self {
        Self::Text(text.to_string())
    }

    pub fn code(text: &str) -> Self {
        Self::Code(text.to_owned())
    }

    fn html(&self) -> String {
        match self {
            Self::Text(text) => escape(text),
            Self::Code(text) => format!("<code>{}</code>", escape(text)),
        }
    }

    fn markdown(&self) -> String {
        match self {
            Self::Code(name) if !name.contains(['`', '|', '\n', '\r']) => format!("`{name}`"),
            Self::Text(text) | Self::Code(text) => plain(text),
        }
    }
}

/// Rows with the same columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub title: Option<String>,
    pub heads: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// Names and what belongs to them.
pub type Facts = Vec<(String, Cell)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub title: String,
    pub text: Option<String>,
    pub facts: Facts,
    pub grids: Vec<Grid>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub language: &'static str,
    pub title: String,
    pub name: String,
    pub facts: Facts,
    /// What the organizer writes to the readers. In Markdown, it is Markdown.
    pub note: String,
    pub sections: Vec<Section>,
    pub end: Vec<String>,
}

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            letter => safe.push(letter),
        }
    }
    safe
}

/// Text that means nothing else in Markdown. Teams choose their names themselves.
fn plain(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for letter in text.replace("\r\n", " ").chars() {
        match letter {
            '\n' | '\r' => safe.push(' '),
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '\\' | '|' | '`' | '*' | '_' | '[' | ']' | '>' | '#' | '~' => {
                safe.push('\\');
                safe.push(letter);
            }
            letter => safe.push(letter),
        }
    }
    safe
}

fn facts_html(facts: &Facts) -> String {
    let fact = |(name, cell): &(String, Cell)| {
        format!("<dt>{}</dt><dd>{}</dd>", escape(name), cell.html())
    };
    match facts.is_empty() {
        true => String::new(),
        false => format!("<dl>{}</dl>", facts.iter().map(fact).collect::<String>()),
    }
}

fn facts_markdown(facts: &Facts) -> String {
    let fact =
        |(name, cell): &(String, Cell)| format!("- **{}**: {}", plain(name), cell.markdown());
    facts.iter().map(fact).collect::<Vec<_>>().join("\n")
}

impl Grid {
    fn html(&self) -> String {
        let title = self.title.as_ref();
        let title = title.map_or_else(String::new, |title| format!("<h3>{}</h3>", escape(title)));
        let head = |head: &String| format!("<th scope=\"col\">{}</th>", escape(head));
        let heads: String = self.heads.iter().map(head).collect();
        let cell = |cell: &Cell| format!("<td>{}</td>", cell.html());
        let row =
            |row: &Vec<Cell>| format!("<tr>{}</tr>", row.iter().map(cell).collect::<String>());
        let rows: String = self.rows.iter().map(row).collect();
        format!("{title}<table><thead><tr>{heads}</tr></thead><tbody>{rows}</tbody></table>")
    }

    fn markdown(&self) -> String {
        let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
        let mut lines = vec![
            line(self.heads.iter().map(|head| plain(head)).collect()),
            line(self.heads.iter().map(|_| "---".to_owned()).collect()),
        ];
        let row = |row: &Vec<Cell>| line(row.iter().map(Cell::markdown).collect());
        lines.extend(self.rows.iter().map(row));
        let table = lines.join("\n");
        match &self.title {
            Some(title) => format!("### {}\n\n{table}", plain(title)),
            None => table,
        }
    }
}

impl Document {
    /// What is inside of the page.
    pub fn body(&self) -> String {
        let section = |section: &Section| {
            let text = section.text.as_ref();
            let text = text.map_or_else(String::new, |text| format!("<p>{}</p>", escape(text)));
            let grids: String = section.grids.iter().map(Grid::html).collect();
            let (title, facts) = (escape(&section.title), facts_html(&section.facts));
            format!("<section><h2>{title}</h2>{text}{facts}{grids}</section>")
        };
        let end = |line: &String| format!("<p>{}</p>", escape(line));
        format!(
            "<header><h1>{}</h1><p class=\"name\">{}</p>{}<p class=\"note\">{}</p></header>{}<footer>{}</footer>",
            escape(&self.title),
            escape(&self.name),
            facts_html(&self.facts),
            escape(&self.note),
            self.sections.iter().map(section).collect::<String>(),
            self.end.iter().map(end).collect::<String>(),
        )
    }

    /// A page that needs nothing else.
    pub fn html(&self) -> String {
        format!(
            "<!doctype html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n<title>{} — {}</title>\n<style>\n{}</style>\n</head>\n<body>\n<main class=\"report\">{}</main>\n</body>\n</html>\n",
            self.language,
            escape(&self.title),
            escape(&self.name),
            include_str!("../../web/report.css"),
            self.body(),
        )
    }

    pub fn markdown(&self) -> String {
        let mut parts = vec![
            format!("# {}", plain(&self.title)),
            format!("## {}", plain(&self.name)),
            facts_markdown(&self.facts),
            self.note.clone(),
        ];
        for section in &self.sections {
            parts.push(format!("## {}", plain(&section.title)));
            parts.extend(section.text.as_ref().map(|text| plain(text)));
            parts.push(facts_markdown(&section.facts));
            parts.extend(section.grids.iter().map(Grid::markdown));
        }
        parts.push("---".to_owned());
        parts.extend(self.end.iter().map(|line| plain(line)));
        parts.retain(|part| !part.trim().is_empty());
        parts.join("\n\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Document {
        let rows = vec![vec![
            Cell::text("<b>|_x_"),
            Cell::code("p-1"),
            Cell::code("a`|b"),
        ]];
        Document {
            language: "ja",
            title: "Report".into(),
            name: "Cup & Co".into(),
            facts: vec![("Event ID".into(), Cell::code("E1"))],
            note: "Thanks\n<script>".into(),
            sections: vec![Section {
                title: "Teams".into(),
                text: Some("All of them.".into()),
                grids: vec![Grid {
                    title: Some("People".into()),
                    heads: vec!["Team".into(), "Problem".into(), "Odd".into()],
                    rows,
                }],
                ..Section::default()
            }],
            end: vec!["TenkaCloud | made".into()],
        }
    }

    #[test]
    fn takes_nothing_as_markup() {
        let page = document().html();
        assert!(page.starts_with("<!doctype html>") && page.contains("Cup &amp; Co"));
        assert!(page.contains("<td>&lt;b&gt;|_x_</td><td><code>p-1</code></td>"));
        assert!(!page.contains("<script>") && page.contains(".report"));
        // The page can be read without anything from a server.
        assert!(!page.contains("url(") && !page.contains("http"));
    }

    #[test]
    fn says_the_same_in_markdown() {
        let expected = "# Report\n\n## Cup &amp; Co\n\n- **Event ID**: `E1`\n\nThanks\n<script>\n\n## Teams\n\nAll of them.\n\n### People\n\n| Team | Problem | Odd |\n| --- | --- | --- |\n| &lt;b\\>\\|\\_x\\_ | `p-1` | a\\`\\|b |\n\n---\n\nTenkaCloud \\| made\n";
        assert_eq!(document().markdown(), expected);
    }
}
