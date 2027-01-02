//! The problems that this server can hold.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::T;

use crate::state::Console;

/// What a problem says in English, where it says it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Words {
    name: Option<String>,
    short_description: Option<String>,
    description: Option<String>,
    learning_goals: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Translations {
    en: Words,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Runtime {
    provider: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Scoring {
    kind: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Author {
    pub name: String,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Metadata {
    name: String,
    category: String,
    status: String,
    difficulty: u64,
    estimated_duration: String,
    short_description: String,
    tags: Vec<String>,
    authors: Vec<Author>,
    runtime: Runtime,
    scoring: Option<Scoring>,
    i18n: Translations,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Content {
    description: String,
    learning_goals: Vec<String>,
    i18n: Translations,
    authors: Vec<Author>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    #[serde(default)]
    pub registered: bool,
    #[serde(rename = "problemId")]
    pub id: String,
    name: String,
    /// What runs it on this server.
    runtime: String,
    /// The clouds that each team needs an account of.
    #[serde(default)]
    providers: Vec<String>,
    #[serde(default)]
    pub supports_divisions: bool,
    /// CTFd can judge the answers instead of this server.
    #[serde(default)]
    pub supports_ctfd: bool,
    #[serde(default)]
    pub supports_external: bool,
    #[serde(default)]
    content: Content,
    #[serde(default)]
    metadata: Metadata,
}

/// The English text where the visitor reads English and there is one.
fn either<'a>(t: T, japanese: &'a str, english: Option<&'a String>) -> &'a str {
    let english = english.filter(|text| !text.trim().is_empty());
    t.either(japanese, english.map(String::as_str))
}

impl Problem {
    pub fn name(&self, t: T) -> String {
        let name = &self.metadata.name;
        let name = if name.is_empty() { &self.name } else { name };
        either(t, name, self.metadata.i18n.en.name.as_ref()).to_owned()
    }

    /// One sentence about it.
    pub fn summary(&self, t: T) -> &str {
        let english = self.metadata.i18n.en.short_description.as_ref();
        either(t, &self.metadata.short_description, english)
    }

    /// All of it, as Markdown.
    pub fn description(&self, t: T) -> &str {
        let english = self.content.i18n.en.description.as_ref();
        match either(t, &self.content.description, english) {
            "" => self.summary(t),
            text => text,
        }
    }

    pub fn goals(&self, t: T) -> &[String] {
        match &self.content.i18n.en.learning_goals {
            Some(goals) if !t.ja() => goals,
            _ => &self.content.learning_goals,
        }
    }

    pub fn category(&self) -> &str {
        &self.metadata.category
    }

    pub fn status(&self) -> &str {
        &self.metadata.status
    }

    pub fn difficulty(&self) -> u64 {
        self.metadata.difficulty
    }

    /// How long it takes. The catalog says it in Japanese only.
    pub fn duration(&self, t: T) -> String {
        let duration = &self.metadata.estimated_duration;
        let english = (!t.ja()).then(|| in_english(duration)).flatten();
        english.unwrap_or_else(|| duration.clone())
    }

    pub fn authors(&self) -> Vec<(String, Option<String>)> {
        let authors = match &*self.content.authors {
            [] => &self.metadata.authors,
            authors => authors,
        };
        let person = |author: &Author| (author.name.clone(), author.url.clone());
        authors.iter().map(person).collect()
    }

    pub fn scoring(&self) -> Option<&str> {
        self.metadata.scoring.as_ref().map(|scoring| &*scoring.kind)
    }

    /// All teams play one battle of this kind together, so an event holds only one.
    pub fn is_shared(&self) -> bool {
        self.runtime == "coordination"
    }

    /// The clouds that a team needs an account of.
    pub fn clouds(&self) -> Vec<String> {
        match &*self.providers {
            [] if self.runtime == "cloudformation" => vec!["aws".into()],
            providers => providers.to_vec(),
        }
    }

    /// Where it runs: clouds, or `docker` or `local`.
    pub fn places(&self) -> Vec<String> {
        match (&*self.providers, &self.metadata.runtime.provider) {
            ([], Some(provider)) => vec![provider.clone()],
            ([], None) => vec![self.runtime.clone()],
            (providers, _) => providers.to_vec(),
        }
    }

    /// Where it runs, for people.
    pub fn environment(&self, t: T) -> String {
        let name = |place: &String| match &**place {
            "aws" => "AWS".to_owned(),
            "gcp" => "Google Cloud".to_owned(),
            "azure" => "Azure".to_owned(),
            "sakura" => t.text("cloud_connections.sakura"),
            "docker" => "Docker".to_owned(),
            _ => t.text("problems.place_local"),
        };
        self.places()
            .iter()
            .map(name)
            .collect::<Vec<_>>()
            .join(" / ")
    }

    pub fn tags(&self) -> Vec<String> {
        self.metadata.tags.clone()
    }
}

/// How much one event can hold here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_teams: usize,
    pub max_event_jobs: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Catalog {
    #[serde(default, rename = "canAdd")]
    pub can_add: bool,
    #[serde(default, rename = "registrationErrors")]
    pub registration_errors: Vec<String>,
    pub items: Vec<Problem>,
    pub limits: Limits,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, rename = "leftOut")]
    pub left_out: Vec<LeftOut>,
}

/// A duration such as `約90〜120 分（目安）` without its remark, unless it says more than a time.
use tenkacloud_ui::catalog::in_english;

/// A problem that cannot be chosen here.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    pub problem_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub english_name: Option<String>,
    pub details: Option<Problem>,
    pub lacks: String,
    pub reason: String,
}

impl LeftOut {
    /// Whether it was added on this computer.
    pub fn registered(&self) -> bool {
        self.details.as_ref().is_some_and(|known| known.registered)
    }
    pub fn problem(&self, t: T) -> Problem {
        self.details.clone().unwrap_or_else(|| Problem {
            id: self.problem_id.clone(),
            name: self.name(t),
            runtime: self.lacks.clone(),
            ..Problem::default()
        })
    }
    pub fn name(&self, t: T) -> String {
        let name = self.name.as_deref().unwrap_or(&self.problem_id);
        either(t, name, self.english_name.as_ref()).to_owned()
    }
    pub(crate) fn says(&self, t: T) -> String {
        t.text(match &*self.lacks {
            "account" => "problems.left_out_account",
            "amazon" => "problems.left_out_amazon",
            "clouds" => "problems.left_out_clouds",
            "docker" => "problems.left_out_docker",
            "machine" => "problems.left_out_machine",
            _ => {
                let reason = [("reason", self.reason.clone())];
                return t.fill("problems.left_out_other", reason);
            }
        })
    }
}

impl Catalog {
    /// The problems that cannot be chosen here, by what they need.
    pub fn left_out(&self, t: T) -> Vec<(String, Vec<String>)> {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for left_out in &self.left_out {
            let (says, id) = (left_out.says(t), left_out.problem_id.clone());
            match groups.iter_mut().find(|(known, _)| *known == says) {
                Some((_, ids)) => ids.push(id),
                None => groups.push((says, vec![id])),
            }
        }
        groups
    }

    pub fn find(&self, id: &str) -> Option<&Problem> {
        self.items.iter().find(|problem| problem.id == id)
    }

    /// How often each value occurs, the most frequent first.
    fn count<'a>(values: impl Iterator<Item = String> + 'a) -> Vec<(String, usize)> {
        let mut counts = BTreeMap::new();
        for value in values {
            *counts.entry(value).or_insert(0) += 1;
        }
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by_key(|(_, count)| Reverse(*count));
        counts
    }

    /// Filter first, keeping only a live attempt pinned above the matches.
    pub fn play_list(
        &self,
        t: T,
        search: Search,
        active: Option<&str>,
        retry: Option<&str>,
        ready: impl Fn(&Problem) -> bool,
        solved: impl Fn(&str) -> bool,
    ) -> Vec<Problem> {
        let mut items: Vec<_> = self
            .items
            .iter()
            .filter(|p| active == Some(&p.id) || search.finds(t, p))
            .cloned()
            .collect();
        items.sort_by_key(|p| {
            (
                active != Some(&p.id),
                !p.registered,
                !ready(p),
                retry != Some(&p.id),
                solved(&p.id),
                p.id != "hello-world",
                p.difficulty(),
                p.category() == "Battle",
            )
        });
        items
    }

    pub fn play_themes(&self) -> Vec<(String, usize)> {
        let missing = self
            .left_out
            .iter()
            .filter_map(|entry| entry.details.as_ref());
        Self::count(self.items.iter().chain(missing).flat_map(Problem::tags))
    }
    pub fn themes(&self) -> Vec<(String, usize)> {
        Self::count(self.items.iter().flat_map(Problem::tags))
    }

    pub fn scorings(&self) -> Vec<(String, usize)> {
        let kinds = self.items.iter().filter_map(Problem::scoring);
        Self::count(kinds.map(str::to_owned))
    }
}

pub use tenkacloud_ui::catalog::Search;
pub trait FindProblem {
    fn finds(self, t: T, problem: &Problem) -> bool;
}
impl FindProblem for Search {
    fn finds(self, t: T, problem: &Problem) -> bool {
        self.matches(tenkacloud_ui::catalog::SearchItem {
            id: &problem.id,
            name: &problem.name(t),
            summary: problem.summary(t),
            tags: &problem.tags(),
            category: problem.category(),
            difficulty: problem.difficulty(),
            scoring: problem.scoring().unwrap_or_default(),
        })
    }
}

/// The catalog, as soon as the server has sent it.
#[derive(Clone, Copy)]
pub struct Offers {
    console: Console,
    pub catalog: RwSignal<Option<Catalog>>,
    pub error: RwSignal<Option<String>>,
    pub loading: RwSignal<bool>,
    polling: RwSignal<bool>,
}

impl Offers {
    pub fn provide(console: Console) -> Self {
        let offers = Self {
            console,
            catalog: RwSignal::new(None),
            error: RwSignal::new(None),
            loading: RwSignal::new(false),
            polling: RwSignal::new(false),
        };
        provide_context(offers);
        offers
    }

    pub fn load(self) {
        self.request(false);
    }

    pub fn poll(self) {
        self.request(true);
    }

    fn request(self, background: bool) {
        if self.loading.get_untracked() || self.polling.get_untracked() {
            return;
        }
        let busy = if background {
            self.polling
        } else {
            self.loading
        };
        busy.set(true);
        spawn_local(async move {
            match self
                .console
                .send::<Catalog>(Call::get("host/catalog"))
                .await
            {
                Ok(mut catalog) => {
                    let by_name = |a: &Problem, b: &Problem| {
                        b.registered
                            .cmp(&a.registered)
                            .then_with(|| tenkacloud_core::js::locale_compare(&a.id, &b.id))
                    };
                    catalog.items.sort_by(by_name);
                    self.error.set(None);
                    if self
                        .catalog
                        .with_untracked(|old| old.as_ref() != Some(&catalog))
                    {
                        self.catalog.set(Some(catalog));
                    }
                }
                Err(_) if background => {}
                Err(failure) => self.error.set(Some(failure.to_string())),
            }
            busy.set(false);
        });
    }

    /// Hosts predating saved names in the event response only send the identifier.
    pub fn event_name(self, t: T, target: &crate::model::Target) -> String {
        match &target.name {
            Some(name) => either(t, name, target.english_name.as_ref()).to_owned(),
            None => self.name(t, &target.problem_id),
        }
    }

    /// The name of a problem, or its identifier when it is not offered any more.
    pub fn name(self, t: T, id: &str) -> String {
        self.catalog.with(|catalog| {
            let problem = catalog.as_ref().and_then(|catalog| catalog.find(id));
            problem.map_or_else(|| id.to_owned(), |problem| problem.name(t))
        })
    }
}

pub fn use_offers() -> Offers {
    expect_context()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tenkacloud_ui::i18n::Locale;

    use super::*;
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn reads_a_problem_in_both_languages() {
        screen(|shown| {
            let t = shown.t;
            let english = json!({ "metadata": { "name": "名前", "difficulty": 1,
                "i18n": { "en": { "name": "Name", "shortDescription": " " } }, "shortDescription": "短い" } });
            let known = catalog(vec![problem("p1", english)]);
            let known = known.find("p1").expect("the problem");
            t.speak(Locale::Ja);
            assert_eq!(known.name(t), "名前");
            t.speak(Locale::En);
            assert_eq!((&*known.name(t), known.summary(t)), ("Name", "短い"));
            assert_eq!(known.goals(t), ["A goal."]);
        });
    }

    #[test]
    fn says_how_long_a_problem_takes_in_english() {
        let known = [
            ("90 分", "90 minutes"),
            ("約40分", "about 40 minutes"),
            ("5〜240 分（開始時に主催者が選択）", "5–240 minutes"),
        ];
        for (duration, english) in known {
            assert_eq!(in_english(duration).as_deref(), Some(english));
        }
        assert_eq!(in_english("半日"), None);
    }

    #[test]
    fn finds_problems() {
        screen(|shown| {
            let t = shown.t;
            let secret = json!({ "metadata": { "name": "Lattice", "category": "Battle", "difficulty": 4,
                "tags": ["secrets"], "scoring": { "kind": "verify" } } });
            let known = catalog(vec![problem("web", json!({})), problem("lattice", secret)]);
            let search = Search::default();
            let found = || -> Vec<&str> {
                let found = known.items.iter().filter(|it| search.finds(t, it));
                found.map(|it| &*it.id).collect()
            };
            search.text.set("  ".into());
            assert!(!search.is_active() && found().len() == 2);
            search.text.set("Secret".into());
            assert_eq!(found(), ["lattice"]);
            search.text.set("PROBLEM WEB".into());
            assert_eq!(found(), ["web"]);
            search.clear();
            search.themes.set(vec!["secrets".into(), "web".into()]);
            assert!(search.is_active() && found().len() == 2);
            search.every_theme.set(true);
            assert!(found().is_empty());
            search.clear();
            search.difficulties.set(vec!["4".into()]);
            search.scorings.set(vec!["verify".into()]);
            search.category.set("Battle".into());
            assert_eq!(found(), ["lattice"]);
            assert_eq!(known.themes(), [("secrets".into(), 1), ("web".into(), 1)]);
            assert_eq!(known.scorings(), [("verify".into(), 1)]);
        });
    }

    #[test]
    fn knows_the_clouds_a_team_needs() {
        screen(|shown| {
            let of = |added| {
                let known = catalog(vec![problem("p", added)]);
                let problem = &known.items[0];
                (problem.clouds(), problem.environment(shown.t))
            };
            assert_eq!(of(json!({})), (vec![], "Docker".into()));
            let aws = json!({ "runtime": "cloudformation", "metadata": { "runtime": { "provider": "aws" } } });
            assert_eq!(of(aws), (vec!["aws".into()], "AWS".into()));
            let both =
                json!({ "runtime": "composite", "providers": ["aws", "gcp"], "metadata": {} });
            let clouds = vec!["aws".into(), "gcp".into()];
            assert_eq!(of(both), (clouds, "AWS / Google Cloud".into()));
        });
    }
}
