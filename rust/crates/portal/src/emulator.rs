//! What a terminal shows, and what its keys mean.

use std::collections::VecDeque;
use std::num::NonZeroU16;

use vt100::capture::RowContents;
use vt100::{Callbacks, Cell, Color, Parser, Screen};

const HISTORY: usize = 500;
/// Erases what has been scrolled away.
const FORGET: &str = "\x1b[3J";

/// Characters that look the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: String,
    /// One character that is two cells wide.
    pub wide: bool,
    pub cursor: bool,
}

pub type Row = Vec<Run>;

/// What a program asked of the terminal, and what left the screen at its top.
#[derive(Default)]
struct Events {
    answers: String,
    scrolled: Vec<String>,
}

impl Callbacks for Events {
    fn unhandled_csi(
        &mut self,
        screen: &mut Screen,
        mark: Option<u8>,
        _: Option<u8>,
        parameters: &[&[u16]],
        last: char,
    ) {
        let first = parameters.first().and_then(|values| values.first());
        match (mark, last, first) {
            // Shells ask where the cursor is before they draw a line.
            (None, 'n', Some(6)) => {
                let (row, column) = screen.cursor_position();
                let answer = format!("\x1b[{};{}R", row + 1, column + 1);
                self.answers.push_str(&answer);
            }
            (None, 'n', Some(5)) => self.answers.push_str("\x1b[0n"),
            (None, 'c', _) => self.answers.push_str("\x1b[?1;2c"),
            _ => {}
        }
    }

    fn on_scroll(&mut self, row: RowContents<'_>, alternate_screen: bool) {
        if !alternate_screen {
            let mut text = String::new();
            // Writing to a text cannot fail.
            let _ = row.write_formatted_basic(&mut text, &mut Default::default());
            self.scrolled.push(text);
        }
    }
}

pub struct Emulator {
    parser: Parser<Events>,
    /// The rows above the screen, each with a number that no other row had.
    pub history: VecDeque<(u64, Row)>,
    next: u64,
}

fn size(rows: u16, columns: u16) -> (NonZeroU16, NonZeroU16) {
    let at_least_one = |value| NonZeroU16::new(value).unwrap_or(NonZeroU16::MIN);
    (at_least_one(rows), at_least_one(columns))
}

fn parser<C: Callbacks>(rows: u16, columns: u16, callbacks: C) -> Parser<C> {
    let (rows, columns) = size(rows, columns);
    Parser::new_with_callbacks(rows, columns, 0, callbacks)
}

impl Emulator {
    pub fn new(rows: u16, columns: u16) -> Self {
        Self {
            parser: parser(rows, columns, Events::default()),
            history: VecDeque::new(),
            next: 0,
        }
    }

    /// Shows what a program printed. The answer goes back to it.
    pub fn show(&mut self, data: &str) -> String {
        for (index, part) in data.split(FORGET).enumerate() {
            if index > 0 {
                self.history.clear();
            }
            self.parser.process(part.as_bytes());
            self.keep_scrolled();
        }
        std::mem::take(&mut self.parser.callbacks_mut().answers)
    }

    fn keep_scrolled(&mut self) {
        let (_, columns) = self.parser.screen().size();
        let mut scrolled = std::mem::take(&mut self.parser.callbacks_mut().scrolled);
        for text in scrolled.split_off(scrolled.len().saturating_sub(HISTORY)) {
            let mut line = parser(1, columns.get(), ());
            line.process(text.as_bytes());
            self.history
                .push_back((self.next, row(line.screen(), 0, None)));
            self.next += 1;
        }
        let too_many = self.history.len().saturating_sub(HISTORY);
        self.history.drain(..too_many);
    }

    pub fn resize(&mut self, rows: u16, columns: u16) {
        let (rows, columns) = size(rows, columns);
        self.parser.set_size(rows, columns);
        self.keep_scrolled();
    }

    pub fn rows(&self) -> Vec<Row> {
        let screen = self.parser.screen();
        let cursor = (!screen.hide_cursor()).then(|| screen.cursor_position());
        let rows = 0..screen.size().0.get();
        rows.map(|index| {
            let cursor = cursor.filter(|(row, _)| *row == index);
            row(screen, index, cursor.map(|(_, column)| column))
        })
        .collect()
    }

    /// What a program gets when somebody pastes.
    pub fn pasted(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.parser.screen().bracketed_paste() {
            // The text must not end the pasting itself.
            let text = text.replace('\x1b', "");
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        }
    }

    /// What a program gets for a key, unless the key just types its character.
    pub fn key(&self, key: &Key) -> Option<String> {
        let modifiers = 1 + u8::from(key.shift) + 2 * u8::from(key.alt) + 4 * u8::from(key.control);
        let arrow = |letter: char| {
            if modifiers > 1 {
                format!("\x1b[1;{modifiers}{letter}")
            } else if self.parser.screen().application_cursor() {
                format!("\x1bO{letter}")
            } else {
                format!("\x1b[{letter}")
            }
        };
        let numbered = |number: u8| {
            if modifiers > 1 {
                format!("\x1b[{number};{modifiers}~")
            } else {
                format!("\x1b[{number}~")
            }
        };
        let function = |letter: char| {
            if modifiers > 1 {
                format!("\x1b[1;{modifiers}{letter}")
            } else {
                format!("\x1bO{letter}")
            }
        };
        let escape = if key.alt { "\x1b" } else { "" };
        Some(match &*key.name {
            "Enter" => format!("{escape}\r"),
            "Backspace" => format!("{escape}\x7f"),
            "Tab" if key.shift => "\x1b[Z".to_owned(),
            "Tab" => "\t".to_owned(),
            "Escape" => "\x1b".to_owned(),
            "ArrowUp" => arrow('A'),
            "ArrowDown" => arrow('B'),
            "ArrowRight" => arrow('C'),
            "ArrowLeft" => arrow('D'),
            "Home" => arrow('H'),
            "End" => arrow('F'),
            "Insert" => numbered(2),
            "Delete" => numbered(3),
            "PageUp" => numbered(5),
            "PageDown" => numbered(6),
            "F1" => function('P'),
            "F2" => function('Q'),
            "F3" => function('R'),
            "F4" => function('S'),
            "F5" => numbered(15),
            "F6" => numbered(17),
            "F7" => numbered(18),
            "F8" => numbered(19),
            "F9" => numbered(20),
            "F10" => numbered(21),
            "F11" => numbered(23),
            "F12" => numbered(24),
            name => {
                let mut characters = name.chars();
                let (character, None) = (characters.next()?, characters.next()) else {
                    return None;
                };
                if key.control {
                    let code = match character.to_ascii_uppercase() {
                        letter @ ('@'..='_') => u8::try_from(letter).ok()? - b'@',
                        ' ' | '2' => 0,
                        '/' => 0x1f,
                        '?' => 0x7f,
                        _ => return None,
                    };
                    format!("{escape}{}", char::from(code))
                } else if key.alt && character.is_ascii() {
                    format!("\x1b{character}")
                } else {
                    return None;
                }
            }
        })
    }
}

/// A key that was pressed, named as a browser names it.
#[derive(Clone, Debug, Default)]
pub struct Key {
    pub name: String,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

fn row(screen: &Screen, index: u16, cursor: Option<u16>) -> Row {
    let mut row: Row = vec![];
    let (_, columns) = screen.size();
    for column in 0..columns.get() {
        let Some(cell) = screen.cell(index, column) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let run = Run {
            text: match cell.contents() {
                "" => " ".to_owned(),
                text => text.to_owned(),
            },
            style: style(cell),
            wide: cell.is_wide(),
            cursor: cursor == Some(column),
        };
        match row.last_mut() {
            Some(last)
                if !run.wide
                    && !last.wide
                    && !run.cursor
                    && !last.cursor
                    && last.style == run.style =>
            {
                last.text.push_str(&run.text);
            }
            _ => row.push(run),
        }
    }
    // Nobody wants the empty rest of a line when copying it.
    if let Some(last) = row.last_mut()
        && last.style.is_empty()
        && !last.cursor
    {
        let kept = last.text.trim_end_matches(' ').len();
        last.text.truncate(kept);
        if last.text.is_empty() {
            row.pop();
        }
    }
    row
}

fn style(cell: &Cell) -> String {
    let (mut text, mut back) = (color(cell.fgcolor()), color(cell.bgcolor()));
    if cell.inverse() {
        let shown = text.unwrap_or_else(|| "var(--terminal-text)".to_owned());
        let behind = back.unwrap_or_else(|| "var(--terminal-back)".to_owned());
        (text, back) = (Some(behind), Some(shown));
    }
    let mut style = String::new();
    let mut add = |name: &str, value: &str| {
        style.push_str(name);
        style.push(':');
        style.push_str(value);
        style.push(';');
    };
    if let Some(text) = text {
        add("color", &text);
    }
    if let Some(back) = back {
        add("background", &back);
    }
    if cell.bold() {
        add("font-weight", "700");
    }
    if cell.dim() {
        add("opacity", "0.6");
    }
    if cell.italic() {
        add("font-style", "italic");
    }
    if cell.underline() {
        add("text-decoration", "underline");
    }
    style
}

fn color(color: Color) -> Option<String> {
    const NAMED: [&str; 16] = [
        "#2e3436", "#e06c75", "#7ec96f", "#e5c07b", "#6cb2f7", "#c792ea", "#56c8d8", "#d7dae0",
        "#7f848e", "#ff8a92", "#a5e08f", "#ffd993", "#93ccff", "#dcb1f5", "#86e1ee", "#ffffff",
    ];
    let hex = |red: u8, green: u8, blue: u8| format!("#{red:02x}{green:02x}{blue:02x}");
    Some(match color {
        Color::Default => return None,
        Color::Rgb(red, green, blue) => hex(red, green, blue),
        Color::Idx(index @ 0..=15) => NAMED[usize::from(index)].to_owned(),
        // A cube of six steps in each of the three colours, and 24 grays.
        Color::Idx(index @ 16..=231) => {
            let step = |value: u8| if value == 0 { 0 } else { 55 + 40 * value };
            let index = index - 16;
            hex(step(index / 36), step(index / 6 % 6), step(index % 6))
        }
        Color::Idx(index) => {
            let gray = 8 + 10 * (index - 232);
            hex(gray, gray, gray)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(row: &Row) -> String {
        row.iter().map(|run| &*run.text).collect()
    }

    fn pressed(emulator: &Emulator, name: &str, control: bool) -> Option<String> {
        emulator.key(&Key {
            name: name.to_owned(),
            control,
            ..Key::default()
        })
    }

    #[test]
    fn shows_colours_wide_characters_and_the_cursor() {
        let mut emulator = Emulator::new(2, 10);
        assert_eq!(emulator.show("\x1b[31mab\x1b[0mc漢d"), "");
        let rows = emulator.rows();
        let runs: Vec<_> = rows[0].iter().map(|run| (&*run.text, run.wide)).collect();
        assert_eq!(
            runs,
            [
                ("ab", false),
                ("c", false),
                ("漢", true),
                ("d", false),
                (" ", false)
            ]
        );
        assert_eq!(rows[0][0].style, "color:#e06c75;");
        assert!(rows[0][4].cursor);
        assert!(rows[1].is_empty());
        emulator.show("\x1b[?25l\r\x1b[7mx");
        let rows = emulator.rows();
        assert!(rows[0][0].style.contains("background:var(--terminal-text)"));
        assert!(rows[0].iter().all(|run| !run.cursor));
    }

    #[test]
    fn keeps_what_scrolls_away_until_it_is_erased() {
        let mut emulator = Emulator::new(2, 10);
        emulator.show("\x1b[32mone\x1b[0m\r\ntwo\r\nthree\r\nfour");
        let history: Vec<_> = emulator.history.iter().map(|(_, row)| text(row)).collect();
        assert_eq!(history, ["one", "two"]);
        assert_eq!(emulator.history[0].1[0].style, "color:#7ec96f;");
        assert_eq!(text(&emulator.rows()[1]).trim_end(), "four");
        for _ in 0..HISTORY * 2 {
            emulator.show("x\r\n");
        }
        assert_eq!(emulator.history.len(), HISTORY);
        emulator.show("\x1b[H\x1b[2J\x1b[3J$ ");
        assert!(emulator.history.is_empty());
    }

    #[test]
    fn answers_shells_that_ask() {
        let mut emulator = Emulator::new(5, 20);
        assert_eq!(emulator.show("$ \x1b[6n"), "\x1b[1;3R");
        assert_eq!(emulator.show("\x1b[c"), "\x1b[?1;2c");
    }

    #[test]
    fn translates_keys() {
        let mut emulator = Emulator::new(5, 20);
        let up = |emulator: &Emulator| pressed(emulator, "ArrowUp", false);
        assert_eq!(up(&emulator).as_deref(), Some("\x1b[A"));
        emulator.show("\x1b[?1h");
        assert_eq!(up(&emulator).as_deref(), Some("\x1bOA"));
        assert_eq!(pressed(&emulator, "c", true).as_deref(), Some("\x03"));
        assert_eq!(
            pressed(&emulator, "ArrowLeft", true).as_deref(),
            Some("\x1b[1;5D")
        );
        assert_eq!(pressed(&emulator, "a", false), None);
        assert_eq!(pressed(&emulator, "Shift", false), None);
        assert_eq!(emulator.pasted("a\nb"), "a\rb");
        emulator.show("\x1b[?2004h");
        assert_eq!(
            emulator.pasted("a\x1b[201~\nb"),
            "\x1b[200~a[201~\rb\x1b[201~"
        );
    }
}
