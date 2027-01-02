//! Only organizer-approved teaching material crosses the scoreboard boundary.
//! A projection rather than a redacted copy keeps new private fields out by default.
use crate::js::Num;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(crate) struct Definition {
    problem: Exercise,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Exercise {
    problem_id: String,
    name: String,
    instructions: String,
    i18n: Option<Translations>,
    writeup: Option<String>,
    writeup_i18n: Option<String>,
    scoring: Scoring,
}
#[derive(Deserialize)]
struct Translations {
    en: English,
}
#[derive(Deserialize)]
struct English {
    name: Option<String>,
    instructions: Option<String>,
    label: Option<String>,
    content: Option<String>,
}
#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Scoring {
    #[serde(rename = "verify")]
    Single { points: Num, hints: Vec<Hint> },
    #[serde(rename = "multi-verify")]
    Multiple { checks: Vec<Check> },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    id: String,
    label: String,
    i18n: Option<Translations>,
    points: Num,
    hints: Vec<Hint>,
    writeup: Option<String>,
    writeup_i18n: Option<String>,
}
#[derive(Deserialize)]
struct Hint {
    content: String,
    penalty: Num,
    i18n: Option<Translations>,
}
#[derive(Serialize)]
pub(crate) struct Clue<'a> {
    content: &'a str,
    cost: Num,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Challenge<'a> {
    problem_id: &'a str,
    checkpoint_id: Option<&'a str>,
    name: String,
    category: String,
    instructions: &'a str,
    points: Num,
    hints: Vec<Clue<'a>>,
    writeup: Option<&'a str>,
}

fn translated<'a>(
    english: bool,
    original: &'a str,
    other: &'a Option<Translations>,
    field: fn(&English) -> &Option<String>,
) -> &'a str {
    if english && let Some(text) = other.as_ref().and_then(|v| field(&v.en).as_deref()) {
        text
    } else {
        original
    }
}

impl Definition {
    pub(crate) fn challenges(&self, english: bool) -> Vec<Challenge<'_>> {
        let p = &self.problem;
        let title = translated(english, &p.name, &p.i18n, |v| &v.name);
        let instructions = translated(english, &p.instructions, &p.i18n, |v| &v.instructions);
        let writeup = if english {
            p.writeup_i18n.as_deref().or(p.writeup.as_deref())
        } else {
            p.writeup.as_deref()
        };
        let base = || Challenge {
            problem_id: &p.problem_id,
            checkpoint_id: None,
            name: title.chars().take(80).collect(),
            category: title.chars().take(80).collect(),
            instructions,
            points: Num::default(),
            hints: Vec::new(),
            writeup,
        };
        match &p.scoring {
            Scoring::Single { points, hints } => vec![Challenge {
                points: *points,
                hints: clues(hints, english),
                ..base()
            }],
            Scoring::Multiple { checks } => checks
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let label = translated(english, &c.label, &c.i18n, |v| &v.label);
                    Challenge {
                        checkpoint_id: Some(&c.id),
                        name: format!("{}. {label}", i + 1).chars().take(80).collect(),
                        points: c.points,
                        hints: clues(&c.hints, english),
                        // A shared solution could disclose other checkpoints.
                        writeup: if english {
                            c.writeup_i18n.as_deref().or(c.writeup.as_deref())
                        } else {
                            c.writeup.as_deref()
                        },
                        ..base()
                    }
                })
                .collect(),
        }
    }
}
fn clues(items: &[Hint], english: bool) -> Vec<Clue<'_>> {
    items
        .iter()
        .map(|hint| Clue {
            content: translated(english, &hint.content, &hint.i18n, |v| &v.content),
            cost: hint.penalty,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_and_four_part_exercises_keep_their_points_and_only_public_fields()
    -> crate::error::Result<()> {
        for weights in [&[100][..], &[20, 30, 30, 20], &[50, 50, 50, 50]] {
            let hints =
                json!([{"content":"手がかり","penalty":2,"i18n":{"en":{"content":"Clue"}}}]);
            let checks = weights
                .iter()
                .enumerate()
                .map(|(index, weight)| {
                    json!({
                        "id":format!("part-{index}"),"label":"問題","points":weight,
                        "hints":hints, "writeup":"説明","writeupI18n":"One explanation"
                    })
                })
                .collect::<Vec<_>>();
            let scoring = if weights.len() == 1 {
                json!({"kind":"verify","points":100,"hints":hints})
            } else {
                json!({"kind":"multi-verify","checks":checks})
            };
            let def: Definition = serde_json::from_value(json!({"problem":{
                "name":"名前","instructions":"説明","problemId":"example","scoring":scoring,
                "i18n":{"en":{"name":"Example","instructions":"Read"}},
                "description":"private","secretEnv":["private"],"tags":["private"],"answer":"private",
                "writeup":"shared"
            }}))?;
            let entries = def.challenges(true);
            assert_eq!(entries.len(), weights.len());
            for (entry, points) in entries.iter().zip(weights) {
                assert_eq!(entry.points.0, f64::from(*points));
                assert_eq!(entry.category, "Example");
                assert_eq!(entry.instructions, "Read");
                assert_eq!(entry.hints[0].content, "Clue");
                assert_eq!(entry.problem_id, "example");
                assert_eq!(entry.checkpoint_id.is_some(), weights.len() > 1);
                if weights.len() > 1 {
                    assert_eq!(entry.writeup, Some("One explanation"));
                }
            }
            assert!(!serde_json::to_string(&entries)?.contains("private"));
            assert_eq!(def.challenges(false)[0].category, "名前");
        }
        Ok(())
    }
}
