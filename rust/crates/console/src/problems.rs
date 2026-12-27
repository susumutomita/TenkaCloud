//! The problems that events can have.

use leptos::prelude::*;
use tenkacloud_ui::http::path;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Authors, Badge, Button, Choice, Empty, Field, Line, Loading, More, Notice, Pairs, Panel,
    Segments, Several, Title, Tone, heading_link,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::catalog::{Catalog, Offers, Problem, Search, use_offers};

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
    let places = problem.places();
    // Other places than usual can be told at once.
    let tone = if places == ["aws"] {
        Tone::Quiet
    } else {
        Tone::Good
    };
    let name = |place: &String| match &**place {
        "aws" => "AWS".to_owned(),
        "gcp" => "Google Cloud".to_owned(),
        "azure" => "Azure".to_owned(),
        "sakura" => t.text("cloud_connections.sakura"),
        place => place.to_owned(),
    };
    let places = places.iter().map(name).collect::<Vec<_>>().join(" / ");
    view! {
        <div class="row">
            {category_badge(problem)} <Badge tone=tone>{places}</Badge>
            <Badge tone=Tone::Quiet>{t.fill("problems.badge_difficulty", [difficulty])}</Badge>
            {duration}
        </div>
    }
}

/// How often each value occurs in the catalog.
fn counted(offers: Offers, of: fn(&Catalog) -> Vec<(String, usize)>) -> Vec<(String, usize)> {
    let counted = offers.catalog.with(|catalog| catalog.as_ref().map(of));
    counted.unwrap_or_default()
}

fn times(t: T, count: usize) -> String {
    t.fill("problems.tag_facet_count", [("count", count.to_string())])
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
        <More title=t.at("problem_search.more_filters")>
            <div class="fields">
                <Field label=t.at("problem_search.all_categories")>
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
        </More>
    }
}

/// The fields that narrow the catalog down.
#[component]
fn Filters(search: Search) -> impl IntoView {
    let t = use_t();
    let empty = move || {
        t.text(if search.every_theme.get() {
            "problems.tag_placeholder_and"
        } else {
            "problems.tag_placeholder_or"
        })
    };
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
                    example=t.at("problems.search_placeholder")
                />
            </Field>
            <Field label=t.at("problems.theme_label")>
                <div class="stack xs">
                    <Themes search=search empty=Signal::derive(empty) />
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
                <Field label=t.at("problems.difficulty_label")>
                    <Difficulties search=search empty=t.at("problems.difficulty_placeholder") />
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
        let warnings = warnings
            .into_iter()
            .map(|warning| view! { <div>{warning}</div> });
        Some(view! { <Notice tone=Tone::Warning>{warnings.collect_view()}</Notice> })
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

/// Which problems of the catalog are missing from the list, for whoever looks for one of them.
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
            view! {
                <div>
                    <div class="strong">{says}</div>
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
        any.then(|| view! { <More title=Signal::derive(title)>{groups}</More> })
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
                <Button press=move |()| search.clear()>{t.at("problems.clear_filter")}</Button>
            }
        })
    };
    let theme = move |theme: String| {
        let (name, mine) = (theme.clone(), theme.clone());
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
        let themes = problem.tags().into_iter().map(theme).collect_view();
        view! {
            <article class="card">
                <div class="stack xs">
                    <h3>
                        <Link to=problem_page(&problem.id) class=heading_link()>
                            {name}
                        </Link>
                    </h3>
                    {badges(t, &problem)}
                </div>
                <div>
                    <p>{summary}</p>
                    <Authors people=problem.authors() />
                </div>
                <div>
                    <div class="strong">{t.at("problems.tags_header")}</div>
                    <div class="row">{themes}</div>
                </div>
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
        <Title text=t.at("problems.header") count=Signal::derive(count)>
            {clear}
        </Title>
        <Filters search=search />
        <WithCatalog show=cards />
        <LeftOut />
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
                router.go("/problems")
            }>{t.at("problem_detail.back_short")}</Button>
        </Title>
        <Authors people=problem.authors() />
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
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn lists_what_the_server_offers() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            let mut known = catalog(vec![problem("p1", json!({})), problem("p2", json!({}))]);
            known.warnings.push("No Docker.".into());
            for (id, lacks) in [("p3", "docker"), ("p4", "internal_error"), ("p5", "docker")] {
                known.left_out.push(crate::catalog::LeftOut {
                    problem_id: id.into(),
                    lacks: lacks.into(),
                    reason: "it has no name".into(),
                });
            }
            offers.catalog.set(Some(known));
            let page = view! { <Problems /> }.to_html();
            assert!(
                page.contains("(2)") && page.contains("Problem p2") && page.contains("No Docker.")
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
