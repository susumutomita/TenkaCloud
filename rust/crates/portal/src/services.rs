//! Says on every page when services of the team stop answering, and when they answer again.
//! Somebody who works in a terminal or in the AWS console has nothing else that tells it.

use std::collections::BTreeMap;

use leptos::prelude::*;
use tenkacloud_ui::i18n::{Locale, T};
use tenkacloud_ui::parts::{Button, Notice, Tone};
use tenkacloud_ui::router::use_router;

use crate::model::{Problem, TeamView};
use crate::problems;
use crate::state::Portal;

/// What the last check found.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Checked {
    name: String,
    address: String,
    healthy: u64,
    total: u64,
}

impl Checked {
    fn is_bad(&self) -> bool {
        self.healthy < self.total
    }
}

/// `None` before the first check, which says nothing about the services.
fn checked(problem: &Problem, locale: Locale) -> Option<Checked> {
    let status = problem.application_status.as_ref()?;
    let known = ["healthy", "degraded", "down"].contains(&&*status.overall);
    known.then(|| Checked {
        name: problem.title(locale).to_owned(),
        address: problems::address(&problem.job_id),
        healthy: status.healthy_count,
        total: status.total_count,
    })
}

type All = BTreeMap<String, Checked>;

fn all(view: &TeamView, locale: Locale) -> All {
    let one = |problem: &Problem| Some((problem.job_id.clone(), checked(problem, locale)?));
    view.problems.iter().filter_map(one).collect()
}

/// What there is to say after a check. A notice that somebody closed comes back only with news.
fn told(mut said: All, before: &All, after: &All) -> All {
    said.retain(|job, _| after.contains_key(job));
    for (job, now) in after {
        let was = before.get(job);
        let counts = |one: &Checked| (one.healthy, one.total);
        let changed = was.map(counts) != Some(counts(now));
        let matters = now.is_bad() || was.is_some_and(Checked::is_bad);
        if changed && matters {
            said.insert(job.clone(), now.clone());
        }
    }
    said
}

#[derive(Clone, Copy)]
pub struct Services {
    said: RwSignal<All>,
}

impl Services {
    /// Watches as long as the part of the screen that calls it is shown.
    pub fn watch(portal: Portal, t: T) -> Self {
        let services = Self {
            said: RwSignal::new(All::new()),
        };
        let now = Memo::new(move |_| {
            // Nothing can be repaired after the end.
            if portal.over() {
                return All::new();
            }
            let locale = t.locale();
            portal.view.with(|view| {
                view.as_ref()
                    .map(|view| all(view, locale))
                    .unwrap_or_default()
            })
        });
        Effect::new(move |before: Option<All>| {
            let after = now.get();
            let before = before.unwrap_or_default();
            services
                .said
                .update(|said| *said = told(std::mem::take(said), &before, &after));
            after
        });
        services
    }

    /// One notice for each problem: what is down now, or that everything answers again.
    pub fn notices(self, t: T) -> impl IntoView {
        let router = use_router();
        let one = move |(job, checked): (String, Checked)| {
            let counts = [
                ("healthy", checked.healthy.to_string()),
                ("total", checked.total.to_string()),
            ];
            let bad = checked.is_bad();
            let (tone, title, body) = if bad {
                (Tone::Bad, "services.down_header", "services.down_body")
            } else {
                (Tone::Good, "services.back_header", "services.back_body")
            };
            let address = StoredValue::new(checked.address);
            let elsewhere = move || bad && router.path() != address.get_value();
            let close = move |()| {
                self.said.update(|said| {
                    said.remove(&job);
                });
            };
            view! {
                <Notice tone=tone title=t.fill(title, [("name", checked.name)]) close=close>
                    <p>{t.fill(body, counts)}</p>
                    <Show when=elsewhere>
                        <Button press=move |()| {
                            router.go(&address.get_value());
                        }>{t.at("services.open")}</Button>
                    </Show>
                </Notice>
            }
        };
        move || self.said.get().into_iter().map(one).collect_view()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{problem, screen};

    fn with(healthy: u64) -> All {
        let one = Checked {
            name: "P".into(),
            address: "/problems/job-p".into(),
            healthy,
            total: 2,
        };
        All::from([("job-p".to_owned(), one)])
    }

    #[test]
    fn says_what_stopped_and_what_came_back() {
        let none = All::new();
        // The first check that is fine is no news, and one that is not fine is.
        assert_eq!(told(none.clone(), &none, &with(2)), none);
        assert_eq!(told(none.clone(), &none, &with(1)), with(1));
        // It stops, gets worse, and comes back.
        let stopped = told(none.clone(), &with(2), &with(1));
        assert_eq!(stopped, with(1));
        let worse = told(stopped, &with(1), &with(0));
        assert_eq!(worse, with(0));
        assert_eq!(told(worse, &with(0), &with(2)), with(2));
        // Closed is closed, until something changes.
        assert_eq!(told(none.clone(), &with(1), &with(1)), none);
        assert_eq!(told(none.clone(), &with(1), &with(2)), with(2));
        // What is gone has nothing to say.
        assert_eq!(told(with(1), &with(1), &none), none);
    }

    #[test]
    fn a_notice_names_the_problem_and_how_many_answer() {
        let status = |overall: &str, healthy: u64| {
            json!({ "applicationStatus": {
                "overall": overall, "healthyCount": healthy, "totalCount": 2,
            } })
        };
        let none = json!({ "problems": [problem("p", status("unknown", 0))] });
        screen(none, |shown| {
            let view = shown.portal.view.get_untracked().expect("a view");
            assert_eq!(all(&view, Locale::Ja), All::new());
        });
        let degraded = json!({ "problems": [problem("p", status("degraded", 1))] });
        screen(degraded, |shown| {
            let services = Services {
                said: RwSignal::new(all(
                    &shown.portal.view.get_untracked().expect("a view"),
                    Locale::Ja,
                )),
            };
            let html = services.notices(shown.t).to_html();
            let title = shown
                .t
                .fill("services.down_header", [("name", "p".to_owned())]);
            assert!(html.contains(&title), "{html}");
            assert!(html.contains(&shown.t.text("services.open")), "{html}");
        });
    }
}
