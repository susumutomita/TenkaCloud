//! The problems that events can have.

use leptos::prelude::*;
use tenkacloud_ui::http::path;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Authors, Badge, Button, Empty, Field, Kind, Line, Loading, Notice, Pairs, Panel, Segments,
    Several, Title, Tone,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::catalog::{Catalog, Problem, Search, theme_name, use_offers};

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

/// What kind of problem it is, in a few words each.
pub fn badges(t: T, problem: &Problem) -> impl IntoView + use<> {
    let difficulty = ("label", t.difficulty(problem.difficulty()));
    let duration = Some(problem.duration().to_owned()).filter(|duration| !duration.is_empty());
    let duration = duration.map(|duration| {
        let says = t.fill("problems.badge_duration", [("duration", duration)]);
        view! { <Badge tone=Tone::Quiet>{says}</Badge> }
    });
    let environment = problem.environment();
    view! {
        <div class="row tight">
            {category_badge(problem)} <Badge tone=Tone::Quiet>{environment}</Badge>
            <Badge tone=Tone::Quiet>{t.fill("problems.badge_difficulty", [difficulty])}</Badge>
            {duration}
        </div>
    }
}

/// The fields that narrow the catalog down.
#[component]
pub fn Filters(search: Search) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let of = move |counted: fn(&Catalog) -> Vec<(String, usize)>| {
        let counted = offers.catalog.with(|catalog| catalog.as_ref().map(counted));
        counted.unwrap_or_default()
    };
    let count =
        move |count: usize| t.fill("problems.tag_facet_count", [("count", count.to_string())]);
    let themes = move || {
        let theme = |(theme, times): (String, usize)| {
            let name = theme_name(t, &theme);
            (theme, name, count(times))
        };
        of(Catalog::themes).into_iter().map(theme).collect()
    };
    let scorings = move || {
        let scoring = |(kind, times): (String, usize)| (kind.clone(), kind, count(times));
        of(Catalog::scorings).into_iter().map(scoring).collect()
    };
    let difficulties = move || {
        let level = |level: u64| (level.to_string(), t.difficulty(level), level.to_string());
        (1..=5).map(level).collect()
    };
    let categories = [String::new(), "Battle".into(), "Challenge".into()].map(|category| {
        let name = if category.is_empty() {
            t.text("problems.all")
        } else {
            category.clone()
        };
        (category, name)
    });
    let either = move || {
        let key = if search.every_theme.get() {
            "problems.tag_match_and_button"
        } else {
            "problems.tag_match_or_button"
        };
        let change = move |()| search.every_theme.update(|every| *every = !*every);
        search.themes.with(|themes| themes.len() > 1).then(|| {
            view! {
                <div>
                    <Button kind=Kind::Plain press=change>
                        {t.text(key)}
                    </Button>
                </div>
            }
        })
    };
    view! {
        <Field label=t.at("problems.search_label")>
            <Line
                text=search.text
                kind="search"
                example=t.text("problems.search_placeholder")
            />
        </Field>
        <div class="fields">
            <Field label=t.at("problems.category_label") group=true>
                <Segments
                    label=t.at("problems.category_label")
                    choices=categories.to_vec()
                    chosen=search.category
                    choose=move |category| search.category.set(category)
                />
            </Field>
            <Field label=t.at("problems.theme_label") group=true>
                <Several
                    options=Signal::derive(themes)
                    chosen=search.themes
                    empty=t.at("problems.all")
                />
                {either}
            </Field>
            <Field label=t.at("problems.difficulty_label") group=true>
                <Several
                    options=Signal::derive(difficulties)
                    chosen=search.difficulties
                    empty=t.at("problems.all")
                />
            </Field>
            <Field label=t.at("problems.scoring_label") group=true>
                <Several
                    options=Signal::derive(scorings)
                    chosen=search.scorings
                    empty=t.at("problems.all")
                />
            </Field>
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
        let warning = |warning: &String| {
            let warning = warning.clone();
            view! { <Notice tone=Tone::Warning>{warning}</Notice> }
        };
        offers.catalog.with(|catalog| {
            let warnings = catalog.iter().flat_map(|catalog| &catalog.warnings);
            warnings.map(warning).collect_view()
        })
    };
    view! {
        {error}
        {warnings}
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

#[component]
pub fn Problems() -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let search = Search::new();
    let found = Memo::new(move |_| {
        offers.catalog.with(|catalog| {
            let problems = catalog.iter().flat_map(|catalog| &catalog.items);
            let found = problems.filter(|problem| search.finds(t, problem));
            found.cloned().collect::<Vec<_>>()
        })
    });
    let header = move || {
        let all = offers
            .catalog
            .with(|catalog| catalog.as_ref().map(|catalog| catalog.items.len()));
        let name = t.text("problems.header");
        match all {
            None => name,
            Some(all) if search.is_active() => {
                format!("{name} ({} / {all})", found.with(Vec::len))
            }
            Some(all) => format!("{name} ({all})"),
        }
    };
    let clear = move || {
        search.is_active().then(|| {
            view! {
                <Button press=move |()| search.clear()>{t.at("problems.clear_filter")}</Button>
            }
        })
    };
    let theme = move |theme: String| {
        let name = theme_name(t, &theme);
        let mine = theme.clone();
        let on = Memo::new(move |_| search.themes.with(|themes| themes.contains(&mine)));
        let says = [("tag", name.clone())];
        let label = move || {
            let key = if on.get() {
                "problems.tag_active_aria"
            } else {
                "problems.tag_inactive_aria"
            };
            t.fill(key, says.clone())
        };
        let change = move |_| {
            search.themes.update(|themes| {
                let before = themes.len();
                themes.retain(|other| *other != theme);
                if themes.len() == before {
                    themes.push(theme.clone());
                }
            });
        };
        view! {
            <button
                type="button"
                class="chip"
                aria-pressed=move || if on.get() { "true" } else { "false" }
                aria-label=label
                on:click=change
            >
                {name}
            </button>
        }
    };
    let card = move |problem: Problem| {
        let name = problem.name(t);
        let summary = problem.summary(t).to_owned();
        let themes = problem.themes().into_iter().map(theme).collect_view();
        view! {
            <article class="card">
                <h3>
                    <Link to=problem_page(&problem.id)>{name}</Link>
                </h3>
                {badges(t, &problem)}
                <p>{summary}</p>
                <Authors people=problem.authors() />
                <div class="row tight">{themes}</div>
            </article>
        }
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
    view! {
        <Title text=Signal::derive(header)>{clear}</Title>
        <Panel>
            <Filters search=search />
        </Panel>
        <section class="panel-box">
            <WithCatalog show=cards />
        </section>
    }
}

#[component]
fn Known(problem: Problem) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let ready = if problem.status() == "ready" {
        Tone::Good
    } else {
        Tone::Info
    };
    let status = problem.status().to_owned();
    let status = view! { <Badge tone=ready>{status}</Badge> };
    let facts = vec![
        (
            t.text("problem_detail.label_category"),
            category_badge(&problem).into_any(),
        ),
        (
            t.text("problem_detail.label_difficulty"),
            t.difficulty(problem.difficulty()).into_any(),
        ),
        (
            t.text("problem_detail.label_estimated_duration"),
            problem.duration().to_owned().into_any(),
        ),
        (t.text("problem_detail.label_status"), status.into_any()),
    ];
    let goals = problem.goals(t).to_vec();
    let goals = (!goals.is_empty()).then(|| {
        let goal = |goal: String| view! { <li>{goal}</li> };
        view! {
            <Panel title=t.at("problem_detail.section_learning_goals")>
                <ul>{goals.into_iter().map(goal).collect_view()}</ul>
            </Panel>
        }
    });
    let theme = move |theme: String| {
        let name = theme_name(t, &theme);
        view! { <Badge>{name}</Badge> }
    };
    let themes = problem.themes().into_iter().map(theme).collect_view();
    view! {
        <Title text=problem.name(t) about=Signal::stored(problem.summary(t).to_owned())>
            <Button press=move |()| {
                router.go("/problems")
            }>{t.at("problem_detail.back_short")}</Button>
        </Title>
        <Authors people=problem.authors() />
        <Panel title=t.at("problem_detail.section_overview")>
            <Pairs items=facts />
        </Panel>
        <Panel title=t.at("problem_detail.section_description")>
            <Markdown source=problem.description(t).to_owned() />
        </Panel>
        {goals}
        <Panel title=t.at("problem_detail.section_tags")>
            <div class="row tight">{themes}</div>
        </Panel>
    }
}

#[component]
pub fn ProblemPage(id: String) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let id = StoredValue::new(id);
    let show = move |catalog: &Catalog| {
        if let Some(problem) = catalog.find(&id.get_value()) {
            return view! { <Known problem=problem.clone() /> }.into_any();
        }
        let missing = ("problemId", id.get_value());
        view! {
            <Title text=t.at("problem_detail.not_found_header") />
            <Notice tone=Tone::Bad>{t.fill("problem_detail.not_found_body", [missing])}</Notice>
            <div>
                <Button press=move |()| {
                    router.go("/problems")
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
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn lists_what_the_server_offers() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            let mut known = catalog(vec![problem("p1", json!({})), problem("p2", json!({}))]);
            known.warnings.push("No Docker.".into());
            offers.catalog.set(Some(known));
            let page = view! { <Problems /> }.to_html();
            assert!(
                page.contains("(2)") && page.contains("Problem p2") && page.contains("No Docker.")
            );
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
