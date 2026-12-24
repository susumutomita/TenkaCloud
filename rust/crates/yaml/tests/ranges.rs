//! Scalar positions: what a rewrite replaces must be the scalar and nothing beside it.

use tenkacloud_yaml::{NodeKind, parse};

/// The source text of every scalar, in document order.
fn scalars(text: &str) -> Vec<&str> {
    let document = parse(text).unwrap();
    let mut found = Vec::new();
    let mut pending: Vec<_> = document.root().into_iter().collect();
    while let Some(id) = pending.pop() {
        let node = document.node(id);
        match &node.kind {
            NodeKind::Scalar { .. } => found.push(&text[node.range.0..node.range.1]),
            NodeKind::Seq(items) => pending.extend(items.iter().rev()),
            NodeKind::Map(entries) => {
                pending.extend(entries.iter().rev().flat_map(|(key, value)| [*value, *key]));
            }
            NodeKind::Alias(_) => {}
        }
    }
    found
}

#[test]
fn a_comment_or_space_after_a_scalar_is_not_part_of_it() {
    let text = "a:\n  - \"x # \\\" y\"   # one\n  - 'it''s # z' # two\n  - p#q r  # three\n  - &n plain # four\n\n  - ['s' , \"d\" ,e # five\n    ]\n";
    assert_eq!(
        scalars(text),
        [
            "a",
            "\"x # \\\" y\"",
            "'it''s # z'",
            "p#q r",
            "plain",
            "'s'",
            "\"d\"",
            "e"
        ]
    );
}

#[test]
fn positions_are_bytes_after_wide_characters_and_a_byte_order_mark() {
    assert_eq!(
        scalars("\u{feff}# 競技\nキー: '値' # 注\n"),
        ["キー", "'値'"]
    );
    assert_eq!(scalars("a: ''\r\nb: \"\"\r\n"), ["a", "''", "b", "\"\""]);
}
