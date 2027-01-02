//! What gave a team points and what cost some, for the team itself and for the organizer.

use std::collections::HashMap;

use leptos::prelude::*;
use serde::Deserialize;

use crate::i18n::{T, use_t};
use crate::parts::{Badge, Cell, Nothing, Pages, Row, Table, Tone};
use crate::points::Points;
use crate::time::{local, now, since};

const PAGE: usize = 20;

/// One change of a score.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub problem_id: String,
    pub source: String,
    pub reason: Option<String>,
    pub points: Points,
    pub occurred_at: String,
    /// The score of the team after it. A pinned floor in an older event can make this
    /// higher than the sum of the changes.
    pub projected_total: Option<Points>,
}

/// Where points came from, with its text and how good that is.
fn source(change: &Change) -> (Tone, &'static str) {
    match &*change.source {
        "uptime" => (Tone::Good, "score_changes.source_uptime"),
        "flag" => (Tone::Info, "score_changes.source_flag"),
        "flag-wrong" => (Tone::Bad, "score_changes.source_flag_wrong"),
        "hint" => (Tone::Quiet, "score_changes.source_hint"),
        "gate-bonus" => (Tone::Good, "score_changes.source_gate_bonus"),
        "coordination" => (Tone::Info, "score_changes.source_coordination"),
        "self-report" => (Tone::Quiet, "score_changes.source_self_report"),
        _ => (Tone::Quiet, ""),
    }
}

fn reason(change: &Change) -> String {
    match (&*change.source, &change.reason) {
        ("coordination", Some(reason)) => format!("score_changes.coordination_{reason}"),
        ("uptime", _) if change.points >= 0 => "score_changes.reason_uptime_up".into(),
        ("uptime", _) => "score_changes.reason_uptime_down".into(),
        (source, _) => format!("score_changes.reason_{}", source.replace('-', "_")),
    }
}

/// Whether a problem was at its lowest score already, so that something cost less than it says.
/// The last change comes first.
fn is_held(changes: &[Change]) -> bool {
    let mut before = None::<Points>;
    changes.iter().rev().any(|change| {
        let Some(after) = change.projected_total else {
            return false;
        };
        let told = match before.replace(after) {
            Some(before) => before + change.points,
            // Nobody knows the score before the list begins, except that this one took nothing.
            None if after == 0 => change.points,
            None => return false,
        };
        // Sums of fractions are never quite exact.
        (after + -told).value() > 0.005
    })
}

/// Accepts newest first. Show a single team in order so each total follows the previous one.
#[component]
pub fn Changes(
    changes: Vec<Change>,
    /// The team of each change.
    #[prop(optional)]
    teams: Vec<String>,
    /// What the problems are called. Others keep their id.
    #[prop(optional)]
    titles: HashMap<String, String>,
) -> impl IntoView {
    let t = use_t();
    let count = changes.len().div_ceil(PAGE).max(1);
    let is_several = !teams.is_empty();
    // The newest change is last for a team and first for the organizer.
    let page = RwSignal::new(if is_several { 1 } else { count });
    let is_held = !is_several && is_held(&changes);
    let mut changes = changes;
    if !is_several {
        changes.reverse();
    }
    let none = changes.is_empty().then(|| {
        let (title, about) = ("score_changes.empty_header", "score_changes.empty_hint");
        view! { <Nothing title=t.text(title) about=t.text(about) /> }.into_any()
    });
    let heads = [
        "score_changes.col_occurred_at",
        "score_changes.col_team",
        "score_changes.col_points",
        "score_changes.col_total",
        "score_changes.col_problem",
        "score_changes.col_source",
        "score_changes.col_reason",
    ];
    let heads = heads.into_iter();
    // To a team the reason says it all.
    let organizer = ["score_changes.col_team", "score_changes.col_source"];
    let heads = heads.filter(|head| is_several || !organizer.contains(head));
    let heads = heads.map(|head| t.text(head)).collect::<Vec<_>>();
    let rows = move || {
        let first = (page.get().clamp(1, count) - 1) * PAGE;
        let shown = changes.iter().enumerate().skip(first).take(PAGE);
        let shown = shown.map(|(index, change)| {
            row(t, change, teams.get(index), titles.get(&change.problem_id))
        });
        shown.collect_view()
    };
    view! {
        <div class:changes=!is_several>
            <Table heads=heads rows=rows none=none />
        </div>
        {(count > 1).then(|| view! { <Pages page=page count=count /> })}
        {is_held.then(|| view! { <p class="faint small">{t.at("score_changes.held")}</p> })}
    }
}

fn row(
    t: T,
    change: &Change,
    team: Option<&String>,
    title: Option<&String>,
) -> impl IntoView + use<> {
    let (tone, name) = source(change);
    let name = if name.is_empty() {
        change.source.clone()
    } else {
        t.text(name)
    };
    let key = reason(change);
    // A battle may have reasons that these texts do not know.
    let why = if t.has(&key) {
        t.text(&key)
    } else {
        change.reason.clone().unwrap_or_default()
    };
    let points = if change.points < 0 {
        "strong bad"
    } else {
        "strong good"
    };
    let when = since(Some(&change.occurred_at), now(), t.locale());
    let at = local(&change.occurred_at);
    let source = team.map(|_| {
        view! {
            <Cell>
                <Badge tone=tone>{name}</Badge>
            </Cell>
        }
    });
    let team = team.cloned().map(|team| {
        view! { <Cell>{team}</Cell> }
    });
    let total = change.projected_total;
    let total = total.map_or_else(|| "—".into(), |total| t.points(total));
    let problem = match title.cloned() {
        Some(title) => title.into_any(),
        None => view! { <code>{change.problem_id.clone()}</code> }.into_any(),
    };
    let change = t.points(format!("{:+}", change.points));
    view! {
        <Row>
            <Cell class="when">
                <span title=at>{when}</span>
            </Cell>
            {team}
            <Cell class="points">
                <span class=points>{change}</span>
            </Cell>
            <Cell class="total">
                // Where the rows have no room for their heads.
                <span class="of-total">{t.text("score_changes.col_total")} " "</span>
                {total}
            </Cell>
            <Cell class="problem">{problem}</Cell>
            {source}
            <Cell class="why">{why}</Cell>
        </Row>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    static TEXTS: Texts = Texts {
        ja: "{}",
        en: "{}",
        kept_as: "",
    };

    fn change(source: &str, reason: Option<&str>, points: i32) -> Change {
        Change {
            problem_id: "p".into(),
            source: source.into(),
            reason: reason.map(Into::into),
            points: points.into(),
            occurred_at: "2026-01-01T00:00:00Z".into(),
            projected_total: None,
        }
    }

    fn after(points: i32, total: i32) -> Change {
        Change {
            projected_total: Some(total.into()),
            ..change("hint", None, points)
        }
    }

    #[test]
    fn has_a_text_for_every_reason() {
        Owner::new().with(|| {
            let t = T::provide(&TEXTS);
            for source in [
                "uptime",
                "flag",
                "flag-wrong",
                "hint",
                "gate-bonus",
                "self-report",
            ] {
                for points in [1, -1] {
                    let change = change(source, None, points);
                    assert!(t.has(super::source(&change).1), "{source}");
                    assert!(t.has(&reason(&change)), "{source}");
                }
            }
            let new = change("coordination", Some("new"), -3);
            let page = view! { <Changes changes=vec![new] /> }.to_html();
            assert!(
                page.contains("-3\u{a0}pt") && page.contains(">new<"),
                "{page}"
            );
        });
    }

    #[test]
    fn opens_on_the_page_with_the_newest_change() {
        Owner::new().with(|| {
            T::provide(&TEXTS);
            for (len, rows) in [(20, 20), (21, 1), (40, 20), (41, 1)] {
                let mut changes = vec![change("flag", None, 5); len];
                changes[0] = change("flag", None, 7);
                let page = view! { <Changes changes=changes /> }.to_html();
                assert!(page.contains("+7\u{a0}pt"), "{page}");
                assert_eq!(page.matches("+5\u{a0}pt").count(), rows - 1);
            }
            let changes = vec![change("flag", None, 5); 41];
            let teams = vec![String::from("red"); 41];
            let page = view! { <Changes changes=changes teams=teams /> }.to_html();
            assert_eq!(page.matches("+5\u{a0}pt").count(), 20);
            let is_there = |number: u8| page.contains(&format!(">{number}</button>"));
            assert!(is_there(3) && !is_there(4), "{page}");
        });
    }

    #[test]
    fn reads_a_teams_totals_in_chronological_order() {
        Owner::new().with(|| {
            T::provide(&TEXTS);
            let changes = vec![after(100, 50), after(-30, -50), after(-20, -20)];
            assert!(!is_held(&changes));
            let page = view! { <Changes changes=changes /> }.to_html();
            let first = page.find("-20\u{a0}pt").expect("first hint");
            let second = page.find("-50\u{a0}pt").expect("second total");
            let award = page.find("+100\u{a0}pt").expect("award");
            assert!(first < second && second < award);
        });
    }

    #[test]
    fn explains_a_score_that_did_not_fall() {
        // Older events can still limit the penalty to the points already earned.
        assert!(is_held(&[after(-30, 0), after(-20, 0)]));
        assert!(is_held(&[after(-30, 100), after(100, 100)]));
        assert!(!is_held(&[after(-30, 70), after(100, 100)]));
        // What was there before the list is no surprise.
        assert!(!is_held(&[after(-30, 470), after(100, 500)]));
        assert!(!is_held(&[change("flag", None, -5)]));
        Owner::new().with(|| {
            T::provide(&TEXTS);
            let held = "less than its lowest score";
            let page = view! { <Changes changes=vec![after(-20, 0)] /> }.to_html();
            assert!(page.contains(held) && page.contains("0\u{a0}pt"), "{page}");
            let teams = vec!["red".to_owned()];
            let page = view! { <Changes changes=vec![after(5, 5)] teams=teams /> }.to_html();
            assert!(!page.contains(held) && page.contains("red"), "{page}");
        });
    }
}
