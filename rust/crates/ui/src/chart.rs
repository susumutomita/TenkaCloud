//! How scores went up over time.
//!
//! One line is the reader's own and always has the same color, and the first few others have one
//! each. All further ones are gray, because a hundred colors would tell nobody apart.
//! Pointing at the chart names the closest line.

use std::fmt::Write;

use leptos::ev::PointerEvent;
use leptos::html;
use leptos::prelude::*;
use tenkacloud_core::js::parse_date;

use crate::changes::Change;
use crate::i18n::use_t;
use crate::parts::classes;
use crate::points::Points;
use crate::time;

/// A score that stays as it is until the next point.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub name: String,
    pub own: bool,
    /// Milliseconds since 1970 and the score from then on, the oldest first.
    pub points: Vec<(i64, Points)>,
}

impl Line {
    /// The score after each change, the oldest first. What the server says about it counts,
    /// because the changes alone know nothing of the lowest score of a problem.
    pub fn of_changes<'a>(
        name: String,
        own: bool,
        changes: impl Iterator<Item = &'a Change>,
    ) -> Self {
        let mut total = Points::default();
        let points = changes.filter_map(|change| {
            total = change.projected_total.unwrap_or(total + change.points);
            Some((parse_date(&change.occurred_at)?, total))
        });
        let mut points: Vec<_> = points.collect();
        points.sort_by_key(|(at, _)| *at);
        Self { name, own, points }
    }

    /// Everybody begins with nothing.
    fn at(&self, moment: i64) -> Points {
        let after = self.points.partition_point(|(at, _)| *at <= moment);
        self.points[..after]
            .last()
            .map_or(Points::default(), |(_, score)| *score)
    }
}

/// What part of the world the chart shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scale {
    from: i64,
    to: i64,
    low: i64,
    high: i64,
    step: i64,
}

/// 1, 2 or 5 times a power of ten, so that about four of them fill the height.
fn nice_step(range: i64) -> i64 {
    let mut power = 1;
    loop {
        for step in [1, 2, 5].map(|step| step * power) {
            if step * 5 >= range {
                return step;
            }
        }
        power *= 10;
    }
}

impl Scale {
    fn of(lines: &[Line], now: i64) -> Option<Self> {
        let points = || lines.iter().flat_map(|line| &line.points);
        let from = points().map(|(at, _)| *at).min()?;
        let last = points().map(|(at, _)| *at).max()?;
        let scores = || points().map(|(_, score)| score.value());
        let low = scores().fold(0.0, f64::min).floor() as i64;
        let high = scores().fold(10.0, f64::max).ceil() as i64;
        let step = nice_step(high - low);
        // One moment alone would have no width. Nothing is told about what is still to come.
        let to = last.max(now.min(from + 60_000));
        let from = from.min(to - 60_000);
        Some(Self {
            // The first change is one that the eye can see.
            from: from - (to - from) / 40,
            to,
            low: low.div_euclid(step) * step,
            high: (high + step - 1).div_euclid(step) * step,
            step,
        })
    }

    /// From 0 at the left to 100 at the right.
    fn across(self, at: i64) -> f64 {
        (at - self.from) as f64 / (self.to - self.from) as f64 * 100.0
    }

    /// From 0 at the top to 100 at the bottom.
    fn down(self, score: f64) -> f64 {
        (self.high as f64 - score) / (self.high - self.low) as f64 * 100.0
    }

    fn path(self, line: &Line) -> String {
        let mut path = format!("M0 {:.2}", self.down(0.0));
        for (at, score) in &line.points {
            // Points come at once, not little by little.
            let _ = write!(
                path,
                "H{:.2}V{:.2}",
                self.across(*at),
                self.down(score.value())
            );
        }
        path + "H100"
    }

    /// The line closest to a place in the chart.
    fn closest(self, lines: &[Line], x: f64, y: f64) -> Option<(&Line, i64, Points)> {
        let moment = self.from + (x / 100.0 * (self.to - self.from) as f64) as i64;
        let known = lines.iter().map(|line| (line, line.at(moment)));
        let distance = |score: Points| (self.down(score.value()) - y).abs();
        // On the same height one's own line wins.
        let (line, score) = known.min_by(|(left, a), (right, b)| {
            let nearer = distance(*a).total_cmp(&distance(*b));
            nearer.then(right.own.cmp(&left.own))
        })?;
        Some((line, moment, score))
    }
}

/// How many colors there are that everybody can tell apart.
const COLORS: usize = 5;

/// The names of lines whose ends are far enough apart to be written beside them.
fn apart(ends: Vec<(f64, String)>) -> Vec<(f64, String)> {
    let mut written: Vec<(f64, String)> = Vec::new();
    for (top, name) in ends {
        if written.iter().all(|(other, _)| (other - top).abs() >= 7.0) {
            written.push((top, name));
        }
    }
    written
}

/// Lines of scores.
#[component]
pub fn Steps(#[prop(into)] label: String, lines: Vec<Line>) -> impl IntoView {
    let scale = Scale::of(&lines, time::now())?;
    let plot = NodeRef::<html::Div>::new();
    let pointed = RwSignal::new(None);
    // One's own line is green, and the first few others have colors of their own.
    let mut others = 0;
    let colors: Vec<_> = lines
        .iter()
        .map(|line| {
            others += usize::from(!line.own);
            match (line.own, others) {
                (true, _) => Some("color0".to_owned()),
                (false, ..=COLORS) => Some(format!("color{others}")),
                _ => None,
            }
        })
        .collect();
    let draw = |(line, color): (&Line, &Option<String>)| {
        let class = classes([
            color.as_deref().unwrap_or(""),
            if line.own { "own" } else { "" },
        ]);
        view! { <path class=class d=scale.path(line) vector-effect="non-scaling-stroke"></path> }
    };
    let of = |own: bool| {
        let lines = lines.iter().zip(&colors);
        lines.filter(move |(line, _)| line.own == own)
    };
    // It also lies on top.
    let others = of(false).map(draw).collect_view();
    let own = of(true).map(draw).collect_view();
    let legend = (lines.len() > 1).then(|| {
        let entry = |(line, color): (&Line, &Option<String>)| {
            let color = color.as_ref()?;
            Some(view! {
                <li>
                    <span class=format!("key {color}") aria-hidden="true"></span>
                    {line.name.clone()}
                </li>
            })
        };
        let entries = lines.iter().zip(&colors).filter_map(entry);
        view! { <ul class="legend">{entries.collect_view()}</ul> }
    });
    let count = (scale.high - scale.low) / scale.step;
    let level = |index| {
        let score = scale.low + index * scale.step;
        let top = format!("top:{:.2}%", scale.down(score as f64));
        view! {
            <span class="level" style=top>
                {score}
            </span>
        }
    };
    let levels = (0..=count).map(level).collect_view();
    let line = |index| {
        let top = scale.down((scale.low + index * scale.step) as f64);
        view! { <span class="line" style=format!("top:{top:.2}%")></span> }
    };
    let background = (0..=count).map(line).collect_view();
    let moments = [0, 50, 100].map(|x| {
        let at = scale.from + (scale.to - scale.from) * x / 100;
        // Within a few minutes, only the seconds tell the moments apart.
        let long = scale.to - scale.from > 10 * 60_000;
        let time: String = time::time_of_day(at)
            .chars()
            .take(if long { 5 } else { 8 })
            .collect();
        view! { <span style=format!("left:{x}%")>{time}</span> }
    });
    let ends = lines.iter().zip(&colors);
    let ends = ends.filter(|(_, color)| color.is_some());
    let ends = ends.map(|(line, _)| (scale.down(line.at(scale.to).value()), line.name.clone()));
    let end = |(top, name)| {
        view! {
            <span class="end" style=format!("top:{top:.2}%")>
                {name}
            </span>
        }
    };
    // One line alone is what the heading says.
    let alone = lines.len() == 1;
    let ends = if alone { vec![] } else { apart(ends.collect()) };
    let ends = ends.into_iter().map(end).collect_view();
    let lines = StoredValue::new(lines);
    let point = move |event: PointerEvent| {
        let Some(area) = plot.get_untracked() else {
            return;
        };
        let area = area.get_bounding_client_rect();
        let x = (f64::from(event.client_x()) - area.left()) / area.width() * 100.0;
        let y = (f64::from(event.client_y()) - area.top()) / area.height() * 100.0;
        let found = lines.with_value(|lines| {
            let (line, moment, score) = scale.closest(lines, x.clamp(0.0, 100.0), y)?;
            Some((line.name.clone(), moment, score))
        });
        pointed.set(found);
    };
    let t = use_t();
    let tip = move || {
        let (name, moment, score) = pointed.get()?;
        let (x, y) = (scale.across(moment), scale.down(score.value()));
        // Near the right edge the text goes to the left.
        let side = if x > 60.0 { "tip left" } else { "tip" };
        Some(view! {
            <span class="hair" style=format!("left:{x:.2}%")></span>
            <span class="dot" style=format!("left:{x:.2}%;top:{y:.2}%")></span>
            <span class=side style=format!("left:{x:.2}%;top:{y:.2}%")>
                <strong>{name}</strong>
                {t.points(score)}
                <small>{time::time_of_day(moment)}</small>
            </span>
        })
    };
    Some(view! {
        <figure class="chart" class:alone=alone role="img" aria-label=label>
            <div class="levels">{levels}</div>
            <div
                class="plot"
                node_ref=plot
                on:pointermove=point
                on:pointerdown=point
                on:pointerleave=move |_| {
                    pointed.try_set(None);
                }
            >
                {background}
                <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
                    {others}
                    {own}
                </svg>
                {ends}
                {tip}
            </div>
            <div class="moments">{moments}</div>
        </figure>
        {legend}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{T, Texts};

    static TEXTS: Texts = Texts {
        ja: "{}",
        en: "{}",
        kept_as: "",
    };

    fn line(name: &str, own: bool, changes: &[(i64, i32)]) -> Line {
        let mut total = 0;
        let mut point = |(at, change): &(i64, i32)| {
            total += change;
            (*at, Points::from(total))
        };
        Line {
            name: name.into(),
            own,
            points: changes.iter().map(&mut point).collect(),
        }
    }

    #[test]
    fn adds_up_in_the_order_of_time() {
        let change = |second: u8, points: i32, total: Option<i32>| Change {
            problem_id: "p".into(),
            source: "hint".into(),
            reason: None,
            points: points.into(),
            occurred_at: format!("1970-01-01T00:00:0{second}Z"),
            projected_total: total.map(Points::from),
        };
        let line = |changes: &[Change]| Line::of_changes("a".into(), true, changes.iter()).points;
        let points = line(&[change(1, 20, None), change(2, -5, None)]);
        assert_eq!(points, [(1000, 20.into()), (2000, 15.into())]);
        // A hint costs nothing that the team does not have.
        let points = line(&[change(1, -20, Some(0)), change(2, -30, Some(0))]);
        assert_eq!(points, [(1000, 0.into()), (2000, 0.into())]);
        let line = self::line("a", true, &[(100, 20), (200, -5)]);
        assert_eq!(
            [99, 150, 900].map(|at| line.at(at)),
            [0, 20, 15].map(Points::from)
        );
    }

    #[test]
    fn puts_round_numbers_at_the_side() {
        assert_eq!([0, 10, 11, 26, 700].map(nice_step), [1, 2, 5, 10, 200]);
        let lines = [line("a", true, &[(0, 130), (400_000, -140)])];
        let scale = Scale::of(&lines, i64::MAX).expect("scale");
        assert_eq!((scale.low, scale.high, scale.step), (-50, 150, 50));
        let path = scale.path(&lines[0]);
        assert_eq!(path, "M0 75.00H2.44V10.00H100.00V80.00H100");
        // Whoever has no points yet is there as well.
        assert_eq!(scale.path(&line("b", false, &[])), "M0 75.00H100");
        assert_eq!(Scale::of(&[], i64::MAX), None);
    }

    #[test]
    fn colors_a_few_lines_of_others() {
        let page = |lines: Vec<Line>| {
            Owner::new().with(|| {
                T::provide(&TEXTS);
                view! { <Steps label="Scores" lines=lines /> }.to_html()
            })
        };
        let team = |index: usize| line(&format!("team{index}"), false, &[(0, 10 * index as i32)]);
        let few = page((0..3).map(team).collect());
        assert!(few.contains("color3") && !few.contains("color4"));
        // They are far enough apart.
        assert_eq!(few.matches("class=\"end\"").count(), 3);
        let many = page((0..9).map(team).collect());
        assert!(many.contains("color5") && !many.contains("color6"));
        let mine = page(vec![team(1), line("own", true, &[(0, 1)])]);
        assert!(mine.contains("color0") && mine.contains("color1"));
        let close = [(50.0, "a"), (52.0, "b"), (57.0, "c")];
        let close = close.map(|(top, name)| (top, name.to_owned()));
        assert_eq!(apart(close.to_vec()).len(), 2);
    }

    #[test]
    fn names_the_closest_line() {
        let lines = [
            line("low", false, &[(0, 10), (100_000, 0)]),
            line("late", false, &[(90_000, 100)]),
            line("own", true, &[(0, 10)]),
        ];
        let scale = Scale::of(&lines, i64::MAX).expect("scale");
        let named = |x, y| {
            scale
                .closest(&lines, x, y)
                .map(|(line, _, score)| (&*line.name, score))
        };
        assert_eq!(named(50.0, 0.0), Some(("own", 10.into())));
        assert_eq!(named(95.0, 0.0), Some(("late", 100.into())));
    }
}
