//! What an event came to, to show, print and send.

mod document;
mod skills;

use leptos::prelude::*;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Area, Button, Field, Kind, Loading, Notice, Panel, Tone};
use tenkacloud_ui::points::Points;
use tenkacloud_ui::router::{Redirect, use_router};

use self::document::{Cell, Document, Facts, Grid, Section};
use self::skills::Evidence;
use crate::event::is_event_id;
use crate::model::{Event, Job, JobStatus, Target};
use crate::scores::{Standing, standings};
use crate::source::Source;
use crate::state::use_console;

/// `2026-01-01 09:30 UTC`. Readers may be anywhere.
fn utc(moment: Option<&String>) -> String {
    let moment = moment.and_then(|moment| tenkacloud_core::js::parse_date(moment));
    let Some(moment) = moment.map(tenkacloud_core::js::iso) else {
        return "—".into();
    };
    let (day, time) = moment.split_once('T').unwrap_or((&moment, ""));
    format!("{day} {} UTC", time.get(..5).unwrap_or(time))
}

/// The environment was there once, whatever became of it.
fn was_ready(job: &&Job) -> bool {
    use JobStatus::{Complete, Deleted, Deleting, Stopped};
    matches!(job.status, Complete | Deleted | Deleting | Stopped)
}

/// With one digit behind the point, if it is not 0.
fn tenths(value: f64) -> String {
    let tenths = (value * 10.0 + 0.5).floor() / 10.0;
    match tenths.fract() == 0.0 {
        true => format!("{tenths:.0}"),
        false => format!("{tenths:.1}"),
    }
}

fn summary(t: T, event: &Event) -> Facts {
    let all = event.jobs().count();
    let ready = event.jobs().filter(was_ready).count();
    let failed = event.jobs().filter(|job| job.status.failed()).count();
    let rate = match all {
        0 => "—".into(),
        all => format!("{}%", tenths(ready as f64 * 100.0 / all as f64)),
    };
    let counts = [("ok", ready.to_string()), ("failed", failed.to_string())];
    let counts = t.fill("event_report.stat_success_rate_breakdown", counts);
    let fact = |key, value: String| (t.text(key), Cell::Text(value));
    vec![
        fact("event_report.stat_teams", event.teams.len().to_string()),
        fact(
            "event_report.stat_problems",
            event.problems.len().to_string(),
        ),
        fact("event_report.stat_total_deployments", all.to_string()),
        fact(
            "event_report.stat_success_rate",
            format!("{rate} ({counts})"),
        ),
    ]
}

fn heads<const N: usize>(t: T, keys: [&str; N]) -> Vec<String> {
    keys.map(|key| t.text(key)).to_vec()
}

fn ranking(t: T, event: &Event) -> Vec<Grid> {
    let row = |team: Standing| {
        let points = t.points(team.total);
        vec![
            Cell::text(team.rank),
            Cell::Text(team.name),
            Cell::Text(points),
            Cell::text(team.solved),
        ]
    };
    let grid = |(division, teams): (Option<&str>, Vec<Standing>)| Grid {
        title: division.map(|division| t.text(&format!("divisions.name_{division}"))),
        heads: heads(
            t,
            [
                "event_report.col_rank",
                "event_report.col_team",
                "event_report.col_score",
                "event_report.col_problems_solved",
            ],
        ),
        rows: teams.into_iter().map(row).collect(),
    };
    standings(event).into_iter().map(grid).collect()
}

fn problems(t: T, event: &Event) -> Grid {
    let row = |target: &Target| {
        let id = &target.problem_id;
        let (mut solved, mut points) = (0, Points::default());
        for team in event.score_events_by_team.iter().flatten() {
            let mine = || team.events.iter().filter(|event| event.problem_id == *id);
            let ok = mine().any(|event| event.source == "flag" && event.result == "ok");
            let total = team
                .projected_by_problem
                .as_ref()
                .and_then(|all| all.get(id));
            solved += usize::from(ok);
            points += total
                .copied()
                .unwrap_or_else(|| mine().map(|event| event.points).sum());
        }
        let average = points.value() / event.teams.len().max(1) as f64;
        let jobs = event.jobs_of(id);
        let ready = jobs.iter().filter(was_ready).count();
        vec![
            Cell::code(id),
            Cell::Text(target.default_region.clone().unwrap_or_else(|| "—".into())),
            Cell::text(solved),
            Cell::Text(tenths(average)),
            Cell::Text(format!("{ready} / {}", jobs.len())),
        ]
    };
    Grid {
        title: None,
        heads: heads(
            t,
            [
                "event_report.col_problem_id",
                "event_report.col_region",
                "event_report.col_solved_count",
                "event_report.col_avg_score",
                "event_report.col_deployments",
            ],
        ),
        rows: event.problems.iter().map(row).collect(),
    }
}

/// Wrong answers and everything else that cost points, in the order in which it happened.
fn setbacks(t: T, event: &Event) -> Option<Grid> {
    let teams = event.score_events_by_team.iter().flatten();
    let all = teams.flat_map(|team| team.events.iter().map(move |event| (team, event)));
    let mut all: Vec<_> = all
        .filter(|(_, event)| event.source == "flag-wrong" || event.points < 0)
        .collect();
    all.sort_by_key(|(_, event)| tenkacloud_core::js::parse_date(&event.occurred_at));
    let row = |(team, event): (&crate::model::TeamScores, &crate::model::ScoreEvent)| {
        vec![
            Cell::Text(utc(Some(&event.occurred_at))),
            Cell::Text(team.team_name.clone()),
            Cell::code(&event.problem_id),
            Cell::Text(event.source.clone()),
            Cell::text(event.points),
        ]
    };
    let rows: Vec<_> = all.into_iter().map(row).collect();
    (!rows.is_empty()).then(|| Grid {
        title: None,
        heads: heads(
            t,
            [
                "event_report.col_occurred_at",
                "event_report.col_team",
                "event_report.col_problem_id",
                "event_report.col_source",
                "event_report.col_points",
            ],
        ),
        rows,
    })
}

fn evidence(t: T, event: &Event) -> Grid {
    let unknown = t.text("event_report.skill_unknown");
    let row = |it: Evidence| {
        let state = t.text(&format!("event_report.skill_{}", it.state));
        let reason = t.text(&format!("event_report.skill_reason_{}", it.reason));
        let mut basis = vec![
            format!("event: {}", event.event_id),
            format!("problem: {}", it.problem),
        ];
        let skill = it.skill.map(|skill| {
            let revision = skill.revision.as_ref().unwrap_or(&unknown);
            let known_as = t.text("event_report.skill_revision");
            basis.push(format!("rule: {} / ok", skill.source));
            basis.push(format!("{known_as}: {revision}"));
            let label = if t.ja() { skill.label } else { skill.english };
            format!("{label} ({})", skill.id)
        });
        let seen = it.seen.iter().map(|seen| {
            let (job, source, result) = (&seen.job, &seen.source, &seen.result);
            format!("job: {job}; {source} / {result}; {}", seen.at)
        });
        basis.extend(seen);
        vec![
            Cell::Text(it.team),
            Cell::Text(skill.unwrap_or_else(|| unknown.clone())),
            Cell::Text(format!("{state}: {reason}")),
            Cell::Text(basis.join("; ")),
        ]
    };
    Grid {
        title: None,
        heads: heads(
            t,
            [
                "event_report.skill_team",
                "event_report.skill_skill",
                "event_report.skill_state",
                "event_report.skill_basis",
            ],
        ),
        rows: skills::evidence(event).into_iter().map(row).collect(),
    }
}

/// The whole report. `made` is when.
fn report(t: T, event: &Event, organizer: Option<String>, note: String, made: &String) -> Document {
    let mut facts = Vec::new();
    if let Some(organizer) = organizer {
        facts.push((
            t.text("event_report.field_organizer"),
            Cell::Text(organizer),
        ));
    }
    let (starts, ends) = (utc(event.starts_at.as_ref()), utc(event.ends_at.as_ref()));
    let status = format!("event_list.status_label.{}", event.status.name());
    facts.extend([
        (
            t.text("event_report.field_event_id"),
            Cell::code(&event.event_id),
        ),
        (
            t.text("event_report.field_schedule"),
            Cell::Text(format!("{starts} — {ends}")),
        ),
        (
            t.text("event_report.field_status"),
            Cell::Text(t.text(&status)),
        ),
        (
            t.text("event_report.field_generated_at"),
            Cell::Text(utc(Some(made))),
        ),
    ]);
    let section = |key| Section {
        title: t.text(key),
        ..Section::default()
    };
    let mut sections = vec![
        Section {
            facts: summary(t, event),
            ..section("event_report.section_summary")
        },
        Section {
            grids: ranking(t, event),
            ..section("event_report.section_scoreboard")
        },
        Section {
            grids: vec![problems(t, event)],
            ..section("event_report.section_problems")
        },
        Section {
            text: Some(t.text("event_report.skill_note")),
            grids: vec![evidence(t, event)],
            ..section("event_report.skill_title")
        },
    ];
    if let Some(setbacks) = setbacks(t, event) {
        sections.push(Section {
            text: Some(t.text("event_report.disruptions_description")),
            grids: vec![setbacks],
            ..section("event_report.section_disruptions")
        });
    }
    Document {
        language: if t.ja() { "ja" } else { "en" },
        title: t.text("event_report.title"),
        name: event.name.clone(),
        facts,
        note,
        sections,
        end: vec![t.text("event_report.footer_branding")],
    }
}

#[component]
fn Paper(event: Event) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let organizer = use_console()
        .session
        .with_untracked(|session| session.as_ref()?.name.clone());
    let made = tenkacloud_core::js::iso(tenkacloud_ui::time::now());
    let note = RwSignal::new(t.text("event_report.cover_note_default"));
    let id = StoredValue::new(event.event_id.clone());
    let report = Memo::new(move |_| {
        t.locale();
        report(t, &event, organizer.clone(), note.get(), &made)
    });
    let file = move |kind: &str| id.with_value(|id| format!("event-{id}.{kind}"));
    let page = move |()| {
        let page = report.with_untracked(Document::html);
        browser::download(&file("html"), "text/html;charset=utf-8", &page);
    };
    let text = move |()| {
        let text = report.with_untracked(Document::markdown);
        browser::download(&file("md"), "text/markdown;charset=utf-8", &text);
    };
    view! {
        <div class="stack no-print">
            <div class="row">
                <Button press=move |()| {
                    router.go(&id.with_value(|id| format!("/events/{id}")))
                }>{t.at("event_report.back")}</Button>
                <Button kind=Kind::Primary icon=svg::DOWNLOAD press=page>
                    {t.at("event_report.download_html_button")}
                </Button>
                <Button kind=Kind::Primary icon=svg::DOWNLOAD press=text>
                    {t.at("event_report.download_md_button")}
                </Button>
                <Button icon=svg::FILE press=move |()| browser::print()>
                    {t.at("event_report.print_button")}
                </Button>
            </div>
            <Panel>
                <Field label=t.at("event_report.cover_note_label")>
                    <Area text=note rows=4 example=t.at("event_report.cover_note_placeholder") />
                </Field>
            </Panel>
        </div>
        // Everything in it is escaped, for the file as well.
        <article class="report" inner_html=move || report.with(Document::body)></article>
    }
}

#[component]
pub fn ReportPage(id: String) -> impl IntoView {
    let t = use_t();
    if !is_event_id(&id) {
        return view! { <Redirect to="/events" /> }.into_any();
    }
    let source = Source::<Event>::new(use_console(), None, move || {
        Call::get(path(["events", &id])).query("withScoreEvents", "true")
    });
    let shown = move || match (source.value.get(), source.error()) {
        (Some(event), _) => view! { <Paper event=event /> }.into_any(),
        (None, None) => view! { <Loading text=t.at("event_report.loading") /> }.into_any(),
        (None, Some(why)) => view! {
            <Notice tone=Tone::Bad title=t.at("event_report.error_header")>
                {why}
            </Notice>
        }
        .into_any(),
    };
    shown.into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{event, screen};

    #[test]
    fn adds_up_what_happened() {
        screen(|shown| {
            let score = |source: &str, points: i64, at: &str| {
                json!({
                    "jobId": "j1", "problemId": "p1", "source": source, "points": points,
                    "result": if points > 0 { "ok" } else { "wrong" },
                    "occurredAt": format!("2026-01-01T00:0{at}:00.000Z"),
                })
            };
            let event = event(json!({
                "status": "ENDED", "startsAt": "2026-01-01T00:00:00+09:00",
                "scoreEventsByTeam": [
                    { "teamId": "t1", "teamName": "Red", "events": [
                        score("flag-wrong", -5, "2"), score("flag", 30, "3"),
                    ] },
                    { "teamId": "t2", "teamName": "team-2", "events": [score("hint", -1, "1")] },
                ],
            }));
            let made = "2026-01-02T03:04:05.000Z".to_owned();
            let report = report(shown.t, &event, None, "Hello.".into(), &made);
            assert_eq!(report.facts.len(), 4);
            let schedule = Cell::text("2025-12-31 15:00 UTC — —");
            assert_eq!(report.facts[1].1, schedule);
            let [summary, ranking, problems, _, setbacks] = &*report.sections else {
                panic!("{} sections", report.sections.len());
            };
            assert_eq!(summary.facts[3].1, Cell::text("100% (成功 2 / 失敗 0)"));
            assert_eq!(ranking.grids[0].rows[0][2], Cell::text("25\u{a0}点"));
            assert_eq!(ranking.grids[0].rows[1][2], Cell::text("-1\u{a0}点"));
            let expected = ["ap-northeast-1", "1", "12", "2 / 2"].map(Cell::text);
            assert_eq!(problems.grids[0].rows[0][1..], expected);
            let times: Vec<_> = setbacks.grids[0]
                .rows
                .iter()
                .map(|row| row[0].clone())
                .collect();
            assert_eq!(
                times,
                ["2026-01-01 00:01 UTC", "2026-01-01 00:02 UTC"].map(Cell::text)
            );
        });
    }

    #[test]
    fn shows_the_report_and_ways_to_send_it() {
        screen(|_| {
            let event = event(json!({ "name": "<i>Cup" }));
            let page = view! { <Paper event=event /> }.to_html();
            assert!(page.contains("Markdown をダウンロード") && page.contains("最終順位"));
            assert!(page.contains("&lt;i&gt;Cup") && !page.contains("<i>Cup"));
            // Nobody lost a point.
            assert!(!page.contains("Red Team ログ"));
        });
    }

    #[test]
    fn rounds_like_a_person() {
        assert_eq!(
            [12.0, 12.25, -0.5, 0.0].map(tenths),
            ["12", "12.3", "-0.5", "0"]
        );
    }
}
