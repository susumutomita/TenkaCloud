//! The problems that events can have.

use leptos::prelude::*;
use tenkacloud_ui::http::path;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Authors, Badge, Button, Challenge, ChallengeCard, Choice, Empty, External, Field, Line,
    Loading, Notice, Pairs, Panel, Segments, Several, Title, Tone,
};
use tenkacloud_ui::router::use_router;

use crate::catalog::{Catalog, FindProblem, Offers, Problem, Search, use_offers};

pub fn problem_page(id: &str) -> String {
    format!("/{}", path(["problems", id]))
}

pub fn category_badge(problem: &Problem) -> impl IntoView + use<> {
    let tone = if problem.category() == "Battle" {
        Tone::Bad
    } else {
        Tone::Info
    };
    let category = problem.category().to_owned();
    view! { <Badge tone=tone>{category}</Badge> }
}

pub fn challenge(t: T, problem: &Problem) -> Challenge {
    let mut badges = Vec::new();
    if problem.registered {
        badges.push((Tone::Good, t.text("problems.registered")));
    }
    if problem.category() == "Battle" {
        badges.push((Tone::Bad, "Battle".into()));
    }
    let tone = if problem.places() == ["aws"] {
        Tone::Quiet
    } else {
        Tone::Good
    };
    badges.push((tone, problem.environment(t)));
    badges.extend(tenkacloud_ui::catalog::difficulty_and_time(
        t,
        problem.difficulty(),
        problem.duration(t),
    ));
    Challenge {
        name: problem.name(t),
        to: problem_page(&problem.id),
        summary: problem.summary(t).to_owned(),
        badges,
        authors: problem.authors(),
        tags: problem.tags(),
    }
}

/// How often each value occurs in the catalog.
fn counted(offers: Offers, of: fn(&Catalog) -> Vec<(String, usize)>) -> Vec<(String, usize)> {
    let counted = offers.catalog.with(|catalog| catalog.as_ref().map(of));
    counted.unwrap_or_default()
}

fn times(t: T, count: usize) -> String {
    t.fill("card.tag_facet_count", [("count", count.to_string())])
}

/// Narrows the catalog down to some themes.
#[component]
pub fn Themes(search: Search, #[prop(into)] empty: Signal<String>) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let options = move || {
        let option = |(theme, count): (String, usize)| (theme.clone(), theme, times(t, count));
        counted(offers, Catalog::themes)
            .into_iter()
            .map(option)
            .collect()
    };
    view! { <Several options=Signal::derive(options) chosen=search.themes empty=empty /> }
}

#[component]
pub fn Difficulties(search: Search, #[prop(into)] empty: Signal<String>) -> impl IntoView {
    let t = use_t();
    let options = move || {
        let level = |level: u64| {
            let name = format!("{level} ({})", t.difficulty(level));
            (level.to_string(), name, String::new())
        };
        (1..=5).map(level).collect()
    };
    view! { <Several options=Signal::derive(options) chosen=search.difficulties empty=empty /> }
}

/// What a problem can be, where an empty value means all of them.
fn categories(all: String) -> Vec<(String, String)> {
    let one = |category: &str| (category.to_owned(), category.to_owned());
    vec![(String::new(), all), one("Battle"), one("Challenge")]
}

/// Narrows the problems down for an event, beside more important things.
#[component]
pub fn MoreFilters(search: Search) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let scorings = move || {
        let option = |(kind, count): (String, usize)| (kind.clone(), kind, times(t, count));
        counted(offers, Catalog::scorings)
            .into_iter()
            .map(option)
            .collect()
    };
    view! {
            <div class="fields">
                <Field label=t.at("problem_search.category")>
                    <Choice
                        options=Signal::derive(move || {
                            categories(t.text("problem_search.all_categories"))
                        })
                        chosen=search.category
                        choose=move |category| search.category.set(category)
                    />
                </Field>
                <Field label=t.at("problem_search.scoring_kind_placeholder")>
                    <Several
                        options=Signal::derive(scorings)
                        chosen=search.scorings
                        empty=t.at("problem_search.scoring_kind_placeholder")
                    />
                </Field>
            </div>
    }
}

/// The fields that narrow the catalog down.
#[component]
fn Filters(search: Search) -> impl IntoView {
    let t = use_t();
    let either = move || {
        let key = if search.every_theme.get() {
            "card.tag_match_and_button"
        } else {
            "card.tag_match_or_button"
        };
        let change = move |()| search.every_theme.update(|every| *every = !*every);
        search.themes.with(|themes| themes.len() > 1).then(|| {
            view! {
                <div>
                    <Button press=change>{t.text(key)}</Button>
                </div>
            }
        })
    };
    view! {
        <div class="stack m">
            <Field label=t.at("problems.search_label")>
                <Line
                    text=search.text
                    kind="search"
                    example=t.at("card.search_placeholder")
                />
            </Field>
            <Field label=t.at("card.theme_label")>
                <div class="stack xs">
                    <Themes search=search empty=t.at("problem_search.every_tag") />
                    {either}
                </div>
            </Field>
            <div class="fields">
                <Field label=t.at("problems.category_label") group=true>
                    {move || {
                        view! {
                            <Segments
                                label=t.at("problems.category_label")
                                choices=categories(t.text("problems.all"))
                                chosen=search.category
                                choose=move |category| search.category.set(category)
                            />
                        }
                    }}
                </Field>
                <Field label=t.at("card.difficulty_label")>
                    <Difficulties search=search empty=t.at("problem_search.every_difficulty") />
                </Field>
            </div>
        </div>
    }
}

/// Shows something of the catalog once it is here, and says why when it does not come.
#[component]
pub fn WithCatalog<V: IntoView + 'static>(
    show: impl Fn(&Catalog) -> V + Copy + Send + 'static,
) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let known = Memo::new(move |_| offers.catalog.with(Option::is_some));
    let error = move || {
        let error = offers.error.get()?;
        Some(view! {
            <Notice tone=Tone::Bad title=t.at("local_host.catalog_error_header")>
                {error}
                <div>
                    <Button press=move |()| offers.load() busy=offers.loading>
                        {t.at("nav.refresh_latest")}
                    </Button>
                </div>
            </Notice>
        })
    };
    let warnings = move || {
        let warnings = offers.catalog.with(|catalog| {
            let warnings = catalog.as_ref().map(|catalog| catalog.warnings.clone());
            warnings.filter(|warnings| !warnings.is_empty())
        })?;
        let warnings = warnings.into_iter().map(move |warning| {
            let text = t.text(&format!("problems.warning_{warning}"));
            view! { <div>{text}</div> }
        });
        Some(view! { <Notice tone=Tone::Warning>{warnings.collect_view()}</Notice> })
    };
    view! {
        {error}
        {warnings}
        <RegistrationErrors/>
        {move || {
            if known.get() {
                offers.catalog.with(|catalog| catalog.as_ref().map(show)).into_any()
            } else if offers.loading.get() {
                view! { <Loading /> }.into_any()
            } else {
                ().into_any()
            }
        }}
    }
}

/// Show local pack diagnostics and let the organizer copy repair instructions.
#[component]
pub fn RegistrationErrors() -> impl IntoView {
    let offers = use_offers();
    let t = use_t();
    move || {
        offers.catalog.with(|known| {
            known
                .iter()
                .flat_map(|catalog| catalog.registration_errors.clone())
                .map(move |error| {
                    let prompt = format!("{}\n\n{}", t.text("problems.repair_prompt"), error);
                    view! {<Notice tone=Tone::Bad title=t.at("problems.registration_error")>
                        <div style="overflow-wrap:anywhere;white-space:pre-wrap">{error}</div>
                        <tenkacloud_ui::parts::Copy text=prompt label=t.at("problems.repair")/>
                    </Notice>}
                })
                .collect_view()
        })
    }
}

#[component]
pub fn LeftOut() -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let left_out = Memo::new(move |_| {
        let left_out = |catalog: &Catalog| catalog.left_out(t);
        offers
            .catalog
            .with(|catalog| catalog.as_ref().map(left_out).unwrap_or_default())
    });
    let groups = move || {
        let group = |(says, ids): (String, Vec<String>)| {
            // Whoever installed TenkaCloud has no copy of the document.
            let needs_machine = says == t.text("problems.left_out_machine");
            let link = needs_machine.then(|| crate::solo::guide("machine", t));
            view! {
                <div>
                    <div class="strong">{says}</div>
                    {link.map(|link| view! { <External to=link>{t.at("solo.how")}</External> })}
                    <div>{ids.join(", ")}</div>
                </div>
            }
        };
        left_out.get().into_iter().map(group).collect_view()
    };
    let title = move || {
        let count = left_out.with(|groups| groups.iter().map(|(_, ids)| ids.len()).sum::<usize>());
        t.fill("problems.left_out_title", [("count", count.to_string())])
    };
    move || {
        let any = left_out.with(|groups| !groups.is_empty());
        any.then(|| view! { <Panel title=Signal::derive(title)>{groups}</Panel> })
    }
}

#[component]
pub fn Problems() -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let search = Search::default();
    let found = Memo::new(move |_| {
        offers.catalog.with(|catalog| {
            let problems = catalog.iter().flat_map(|catalog| &catalog.items);
            let found = problems.filter(|problem| search.finds(t, problem));
            let mut found: Vec<Problem> = found.cloned().collect();
            // Whoever brought their own looks for these first.
            found.sort_by_key(|problem| !problem.registered);
            found
        })
    });
    let count = move || {
        let known = |catalog: &Option<Catalog>| catalog.as_ref().map(|catalog| catalog.items.len());
        match offers.catalog.with(known) {
            None => String::new(),
            Some(all) if search.is_active() => format!("({} / {all})", found.with(Vec::len)),
            Some(all) => format!("({all})"),
        }
    };
    let clear = move || {
        search.is_active().then(|| {
            view! {
                <Button press=move |()| search.clear()>{t.at("card.clear_filter")}</Button>
            }
        })
    };
    let card = move |problem: Problem| {
        view! { <ChallengeCard challenge=challenge(t,&problem) selected=search.themes /> }
    };
    let cards = move |_: &Catalog| {
        move || {
            let found = found.get();
            if found.is_empty() {
                let title = if search.is_active() {
                    "problems.empty_filtered"
                } else {
                    "problems.empty"
                };
                return view! { <Empty title=t.text(title)>{clear()}</Empty> }.into_any();
            }
            view! { <div class="cards">{found.into_iter().map(card).collect_view()}</div> }
                .into_any()
        }
    };
    let console = crate::state::use_console();
    let adding = RwSignal::new(false);
    // Only who owns an organization of a shared service reads where its challenges come from.
    let how = move || {
        (console.config().organizations && console.is_owner()).then(|| {
            view! {
                <Button press=move |()| adding.update(|adding| *adding = !*adding)>
                    {t.at("deployed.button")}
                </Button>
            }
        })
    };
    view! {
        <Title text=t.at("problems.header") count=Signal::derive(count)>
            {clear}
            {how}
        </Title>
        {move || adding.get().then(|| view! { <crate::registrations::FromDeployment /> })}
        <Filters search=search />
        <WithCatalog show=cards />
        <LeftOut />
    }
}

fn back_to_list() -> &'static str {
    let config = crate::state::use_console().config();
    if config.local_play {
        "/play"
    } else {
        "/problems"
    }
}

#[component]
fn Known(
    problem: Problem,
    #[prop(optional)] omitted: Option<crate::catalog::LeftOut>,
) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let back = back_to_list();
    let ready = if problem.status() == "ready" {
        Tone::Good
    } else {
        Tone::Info
    };
    let status = t.text(&format!("problems.status_{}", problem.status()));
    let status = view! { <Badge tone=ready>{status}</Badge> };
    let config = crate::state::use_console().config();
    let action = if let Some(entry) = omitted {
        crate::solo::advice(&entry).into_any()
    } else if !config.local_play {
        ().into_any()
    } else if config.in_page {
        view! {<crate::preview::Play detail=problem.clone() />}.into_any()
    } else {
        view! {<crate::solo::Play detail=problem.clone() />}.into_any()
    };
    let mut facts = vec![
        (
            t.text("problem_detail.label_difficulty"),
            t.difficulty(problem.difficulty()).into_any(),
        ),
        (
            t.text("problem_detail.label_estimated_duration"),
            problem.duration(t).into_any(),
        ),
        (t.text("problem_detail.label_status"), status.into_any()),
    ];
    if problem.category() == "Battle" {
        facts.insert(
            0,
            (
                t.text("problem_detail.label_category"),
                category_badge(&problem).into_any(),
            ),
        );
    }
    let goals = problem.goals(t).to_vec();
    let goals = (!goals.is_empty()).then(|| {
        let goal = |goal: String| view! { <li>{goal}</li> };
        view! {
            <Panel title=t.at("problem_detail.section_learning_goals")>
                <div class="markdown">
                    <ul>{goals.into_iter().map(goal).collect_view()}</ul>
                </div>
            </Panel>
        }
    });
    let theme = |theme: String| view! { <Badge tone=Tone::Quiet>{theme}</Badge> };
    let themes = problem.tags().into_iter().map(theme).collect_view();
    view! {
        <Title text=problem.name(t) about=Signal::stored(problem.summary(t).to_owned())>
            <Button press=move |()| {
                router.go(back)
            }>{t.at("problem_detail.back_short")}</Button>
        </Title>
        <Authors people=problem.authors() />
        {action}
        <Panel title=t.at("problem_detail.section_overview")>
            <Pairs items=facts columns=4 apart=true />
        </Panel>
        <Panel title=t.at("problem_detail.section_description")>
            <Markdown source=problem.description(t).to_owned() />
        </Panel>
        {goals}
        <Panel title=t.at("problem_detail.section_tags")>
            <div class="row">{themes}</div>
        </Panel>
    }
}

#[component]
pub fn ProblemPage(id: String) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let back = back_to_list();
    let id = StoredValue::new(id);
    let show = move |catalog: &Catalog| {
        if let Some(problem) = catalog.find(&id.get_value()) {
            return view! { <Known problem=problem.clone() /> }.into_any();
        }
        if let Some(entry) = catalog
            .left_out
            .iter()
            .find(|entry| entry.problem_id == id.get_value())
            && entry.details.is_some()
        {
            return view! {<Known problem=entry.problem(t) omitted=entry.clone() />}.into_any();
        }
        let missing = ("problemId", id.get_value());
        view! {
            <Title text=t.at("problem_detail.not_found_header") />
            <Notice tone=Tone::Bad>{t.fill("problem_detail.not_found_body", [missing])}</Notice>
            <div>
                <Button press=move |()| {
                    router.go(back)
                }>{t.at("problem_detail.back_to_list")}</Button>
            </div>
        }
        .into_any()
    };
    view! { <WithCatalog show=show /> }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn lists_what_the_server_offers() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            let mut known = catalog(vec![problem("p1", json!({})), problem("p2", json!({}))]);
            known.warnings.push("docker_unreachable".into());
            for (id, lacks) in [("p3", "docker"), ("p4", "internal_error"), ("p5", "docker")] {
                known.left_out.push(crate::catalog::LeftOut {
                    problem_id: id.into(),
                    name: None,
                    english_name: None,
                    details: None,
                    lacks: lacks.into(),
                    reason: "it has no name".into(),
                });
            }
            offers.catalog.set(Some(known));
            let page = view! { <Problems /> }.to_html();
            assert!(
                page.contains("(2)")
                    && page.contains("Problem p2")
                    && page.contains("Docker に接続できない")
            );
            assert!(page.contains("(3)") && page.contains("p3, p5"));
            assert!(page.contains("it has no name"));
            let page = view! { <ProblemPage id="p1".into() /> }.to_html();
            assert!(page.contains("A goal.") && page.contains("Long."));
            let page = view! { <ProblemPage id="p9".into() /> }.to_html();
            assert!(page.contains("(p9)"));
        });
    }

    #[test]
    fn says_why_there_is_no_catalog() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            offers.error.set(Some("API 500".into()));
            let page = view! { <Problems /> }.to_html();
            assert!(page.contains("API 500") && !page.contains("class=\"cards\""));
        });
    }
}
