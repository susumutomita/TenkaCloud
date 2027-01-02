//! A new event: its teams, its problems, and where each team plays them.

use std::collections::BTreeSet;

use crate::next::{Action, Step, next as primary};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Map, Value, json};
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Call, Pending, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Button, Check, Choice, Dialog, Empty, Field, Fold, Foot, Kind, Line, Loading, More, Notice,
    Pages, Panel, Title, Tokens, Tone,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::accounts::{Account, Accounts, HostingAccount};
use crate::catalog::{Catalog, FindProblem, Problem, Search, use_offers};
use crate::keys::{AgentKeys, LoginKeys};
use crate::model::{Event, Team};
use crate::problems::{Difficulties, LeftOut, MoreFilters, Themes, WithCatalog};
use crate::purpose::PurposeSearch;
use crate::state::use_console;

const NAME_MAX: usize = 120;
const SLUG_MAX: usize = 40;
const DIVISION_TEXT_MAX: usize = 120;
const PAGE: usize = 6;
pub const DIVISIONS: [&str; 3] = ["human", "pair", "ai"];
const AMAZON: &str = "aws";
/// The clouds whose registration the server can look up.
const CONNECTED: [&str; 3] = ["sakura", "azure", "gcp"];

/// The server refuses every other name of a team.
pub fn is_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    let plain = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    bytes.len() <= SLUG_MAX
        && bytes.first().is_some_and(plain)
        && bytes.last().is_some_and(plain)
        && bytes.iter().all(|byte| plain(byte) || *byte == b'-')
}

/// What is filled in for one team.
#[derive(Clone, Copy, PartialEq)]
struct Row {
    slug: RwSignal<String>,
    /// The key of an AWS account.
    account: RwSignal<String>,
    /// The name that its other clouds are registered under.
    connection: RwSignal<String>,
    division: RwSignal<String>,
}

impl Row {
    fn new(number: usize) -> Self {
        let name = format!("team-{number}");
        Self {
            slug: RwSignal::new(name.clone()),
            account: RwSignal::default(),
            connection: RwSignal::new(name),
            division: RwSignal::default(),
        }
    }
}

/// Everything that is filled in.
#[derive(Clone, Copy)]
struct Draft {
    name: RwSignal<String>,
    /// As it is typed, which can be nothing for a moment.
    count: RwSignal<String>,
    rows: RwSignal<Vec<Row>>,
    problems: RwSignal<Vec<String>>,
    divided: RwSignal<bool>,
    model: RwSignal<String>,
    budget: RwSignal<String>,
    ctfd: RwSignal<bool>,
}

/// What the chosen problems need, and how much of them fits.
#[derive(Clone, Debug, Default, PartialEq)]
struct Plan {
    max_teams: usize,
    max_problems: usize,
    max_jobs: usize,
    amazon: bool,
    /// Every other cloud.
    clouds: Vec<String>,
    shared: usize,
    /// Names of problems that people and agents cannot play apart.
    undividable: Vec<String>,
    /// Some problem of this server can be judged by CTFd.
    offers_ctfd: bool,
    external: bool,
    /// Names of problems that CTFd cannot judge.
    not_for_ctfd: Vec<String>,
}

impl Plan {
    fn of(t: T, catalog: &Catalog, chosen: &[String], teams: usize) -> Self {
        let problems: Vec<_> = chosen.iter().filter_map(|id| catalog.find(id)).collect();
        let mut clouds: BTreeSet<_> = problems.iter().flat_map(|one| one.clouds()).collect();
        let limits = catalog.limits;
        let undividable = problems.iter().filter(|one| !one.supports_divisions);
        let not_for_ctfd = problems
            .iter()
            .filter(|one| !one.supports_ctfd && !one.supports_external);
        Self {
            max_teams: limits
                .max_teams
                .min(limits.max_event_jobs / chosen.len().max(1)),
            max_problems: catalog
                .items
                .len()
                .min(limits.max_event_jobs / teams.max(1)),
            max_jobs: limits.max_event_jobs,
            amazon: clouds.remove(AMAZON),
            clouds: clouds.into_iter().collect(),
            shared: problems.iter().filter(|one| one.is_shared()).count(),
            undividable: undividable.map(|one| one.name(t)).collect(),
            external: !problems.is_empty() && problems.iter().all(|one| one.supports_external),
            offers_ctfd: catalog
                .items
                .iter()
                .any(|one| one.supports_ctfd || one.supports_external),
            not_for_ctfd: not_for_ctfd.map(|one| one.name(t)).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missing {
    Name,
    Problems,
    Account(usize),
    Connect,
    Credential(usize),
    Count,
    Slug(usize),
    Division(usize),
    Model,
    Budget,
    Divided,
    Scoring,
}

impl Missing {
    fn field(self) -> (&'static str, String) {
        use Missing::*;
        match self {
            Name => ("event_create.need_name", "name".into()),
            Problems => ("event_create.need_problem", "problems".into()),
            Account(i) => (
                "event_create.select_verified_placeholder",
                format!("account-{i}"),
            ),
            Connect => ("event_create.no_verified_helper", "connect".into()),
            Credential(i) => ("event_create.credential_name", format!("credential-{i}")),
            Count => ("event_create.team_count_label", "count".into()),
            Slug(i) => ("event_create.col_internal_slug", format!("slug-{}", i + 1)),
            Division(i) => ("divisions.col_division", format!("division-{}", i + 1)),
            Model => ("divisions.agent_model", "model".into()),
            Budget => ("divisions.agent_budget", "budget".into()),
            Divided => ("divisions.create_header", "divided".into()),
            Scoring => ("event_create.advanced_scoring", "scoring".into()),
        }
    }
    fn settings(self) -> bool {
        !matches!(
            self,
            Self::Name | Self::Problems | Self::Account(_) | Self::Connect | Self::Credential(_)
        )
    }
}

struct TeamInput {
    slug: String,
    account: String,
    connection: String,
    division: String,
}
struct Input {
    name: String,
    problems: usize,
    count: String,
    teams: Vec<TeamInput>,
    division: Option<(String, String)>,
    ctfd: bool,
}

fn only_account(accounts: &[Account]) -> Option<String> {
    match accounts {
        [only] if only.verified => Some(only.key()),
        _ => None,
    }
}

fn uses_practice(input: &Input, accounts: &[Account], practice: Option<&str>) -> bool {
    practice.is_some_and(|key| {
        !input.teams.is_empty()
            && accounts
                .iter()
                .any(|a| a.verified && !a.hosting_account && a.key() == key)
            && input.teams.iter().all(|team| team.account == key)
    })
}

fn missing(input: &Input, plan: &Plan, accounts: &[Account]) -> Option<Missing> {
    use Missing::*;
    let fits = |value: &str, max| (1..=max).contains(&tenkacloud_core::js::length(value.trim()));
    if !fits(&input.name, NAME_MAX) || tenkacloud_core::js::length(&input.name) > NAME_MAX {
        return Some(Name);
    }
    if input.problems == 0 || plan.shared >= 2 {
        return Some(Problems);
    }
    let teams = input.teams.len();
    if input.count.trim() != teams.to_string() || !(1..=plan.max_teams).contains(&teams) {
        return Some(Count);
    }
    if input.problems > plan.max_problems {
        return Some(Problems);
    }
    let mut seen = BTreeSet::new();
    for (i, team) in input.teams.iter().enumerate() {
        if plan.amazon {
            if accounts.is_empty() {
                return Some(Connect);
            }
            if !accounts
                .iter()
                .any(|a| a.verified && a.key() == team.account)
            {
                return Some(Account(i));
            }
        }
        if !plan.clouds.is_empty() && !is_slug(&team.connection) {
            return Some(Credential(i));
        }
        if !is_slug(&team.slug) || !seen.insert(&team.slug) {
            return Some(Slug(i));
        }
    }
    if let Some((model, budget)) = &input.division {
        if !plan.undividable.is_empty() {
            return Some(Divided);
        }
        if !fits(model, DIVISION_TEXT_MAX) {
            return Some(Model);
        }
        if !fits(budget, DIVISION_TEXT_MAX) {
            return Some(Budget);
        }
        if let Some(i) = input.teams.iter().position(|t| t.division.is_empty()) {
            return Some(Division(i));
        }
    }
    if input.ctfd && !plan.not_for_ctfd.is_empty() {
        return Some(Scoring);
    }
    None
}

impl Draft {
    fn input(self) -> Input {
        Input {
            name: self.name.get(),
            problems: self.problems.with(Vec::len),
            count: self.count.get(),
            teams: self.rows.with(|rows| {
                rows.iter()
                    .map(|row| TeamInput {
                        slug: row.slug.get(),
                        account: row.account.get(),
                        connection: row.connection.get(),
                        division: row.division.get(),
                    })
                    .collect()
            }),
            division: self
                .divided
                .get()
                .then(|| (self.model.get(), self.budget.get())),
            ctfd: self.ctfd.get(),
        }
    }

    fn new() -> Self {
        Self {
            name: RwSignal::default(),
            count: RwSignal::new("1".into()),
            rows: RwSignal::new(vec![Row::new(1)]),
            problems: RwSignal::default(),
            divided: RwSignal::new(false),
            model: RwSignal::default(),
            budget: RwSignal::default(),
            ctfd: RwSignal::new(false),
        }
    }

    /// Keeps what is filled in for the teams that stay.
    fn resize(self, teams: usize) {
        self.rows.update(|rows| {
            rows.truncate(teams);
            let more = rows.len() + 1..=teams;
            rows.extend(more.map(Row::new));
        });
    }

    fn slugs(self) -> Vec<String> {
        self.rows
            .with(|rows| rows.iter().map(|row| row.slug.get()).collect())
    }

    fn has_twins(self) -> bool {
        let slugs = self.slugs();
        slugs.iter().collect::<BTreeSet<_>>().len() < slugs.len()
    }

    fn undecided(self) -> usize {
        self.rows.with(|rows| {
            let undecided = rows
                .iter()
                .filter(|row| row.division.with(String::is_empty));
            undecided.count()
        })
    }

    #[cfg(test)]
    fn is_ready(self, plan: &Plan) -> bool {
        missing(&self.input(), plan, &[]).is_none()
    }

    /// Whether a team would play in the account that TenkaCloud itself runs in.
    fn is_beside_the_host(self, accounts: &[Account]) -> bool {
        let is_chosen = |key: &str| {
            self.rows.with(|rows| {
                rows.iter()
                    .any(|row| row.account.with(|chosen| chosen == key))
            })
        };
        let mut hosting = accounts.iter().filter(|account| account.hosting_account);
        hosting.any(|account| is_chosen(&account.key()))
    }

    fn body(self, plan: &Plan, accounts: &[Account]) -> Value {
        let team = |row: &Row| {
            let mut team = Map::from_iter([("internalSlug".into(), json!(row.slug.get()))]);
            if self.divided.get() {
                team.insert("division".into(), json!(row.division.get()));
            }
            let account = row.account.get();
            let account = accounts.iter().find(|known| known.key() == account);
            if let Some(account) = account.filter(|_| plan.amazon) {
                team.insert("awsAccountId".into(), json!(account.aws_account_id));
                if let Some(start) = &account.simulator_authority {
                    team.insert("simulatorAuthority".into(), json!(start));
                }
            }
            if !plan.clouds.is_empty() {
                let name = json!(row.connection.get());
                team.insert("nonAwsCredentialTeamSlug".into(), name);
            }
            Value::Object(team)
        };
        let teams: Vec<_> = self.rows.with(|rows| rows.iter().map(team).collect());
        let problem = |id: &String| json!({ "problemId": id });
        let problems: Vec<_> = self
            .problems
            .with(|problems| problems.iter().map(problem).collect());
        let mut body = json!({ "name": self.name.get(), "teams": teams, "problems": problems });
        if self.ctfd.get() {
            body["scoringAuthority"] = json!(if plan.external { "external" } else { "ctfd" });
        }
        if self.divided.get() {
            let trimmed = |text: RwSignal<String>| text.with(|text| text.trim().to_owned());
            body["divisions"] =
                json!({ "agentModel": trimmed(self.model), "agentBudget": trimmed(self.budget) });
        }
        body
    }
}

#[component]
fn Basics(draft: Draft) -> impl IntoView {
    let t = use_t();
    let long = move || {
        let length = draft.name.with(|name| tenkacloud_core::js::length(name));
        let max = ("max", NAME_MAX.to_string());
        (length > NAME_MAX).then(|| t.fill("event_create.name_invalid", [max]))
    };
    view! {
        <Panel title=t.at("event_create.basic_info_header")>
            <div class="fields">
                <Field
                    label=t.at("event_create.name_label")
                    about=t.at("event_create.name_placeholder_example")
                    wrong=Signal::derive(long)
                >
                    <Line text=draft.name />
                </Field>
            </div>
        </Panel>
    }
}

#[component]
fn TeamCount(draft: Draft, plan: Memo<Plan>) -> impl IntoView {
    let t = use_t();
    let most = Memo::new(move |_| plan.with(|plan| plan.max_teams));
    let owner = Owner::current().expect("a component has an owner");
    let count_about = move || {
        let limits = [("min", "1".into()), ("max", most.get().to_string())];
        if most.get() == 0 {
            t.text("event_create.limits_unavailable")
        } else {
            t.fill("event_create.team_count_description", limits)
        }
    };
    let miscounted = move || {
        let count = draft.count.with(|count| count.trim().parse::<usize>());
        let fits = count.is_ok_and(|count| (1..=most.get()).contains(&count));
        let limits = [("min", "1".into()), ("max", most.get().to_string())];
        (most.get() > 0 && !fits).then(|| t.fill("event_create.team_count_invalid", limits))
    };
    let recount = move |typed: String| {
        // More teams than the server has room for would only be refused later.
        if let Ok(count) = typed.trim().parse::<usize>()
            && (1..=most.get_untracked()).contains(&count)
        {
            owner.with(|| draft.resize(count));
        }
    };
    view! {
                <Field
                    label=t.at("event_create.team_count_label")
                    about=Signal::derive(count_about)
                    wrong=Signal::derive(miscounted)
                >
                    <Line
                        text=draft.count
                        kind="number"
                        off=Signal::derive(move || most.get() == 0)
                        change=recount
                    />
                </Field>
    }
}

/// One problem to pick.
#[component]
fn Card(problem: Problem, draft: Draft, plan: Memo<Plan>) -> impl IntoView {
    let t = use_t();
    let id = problem.id.clone();
    let mine = id.clone();
    let on = Memo::new(move |_| draft.problems.with(|chosen| chosen.contains(&mine)));
    let shared = problem.is_shared();
    let reason = Memo::new(move |_| {
        if on.get() {
            return None;
        }
        let max = plan.with(|plan| plan.max_problems);
        if max == 0 {
            Some(t.text("event_create.limits_unavailable"))
        } else if draft.problems.with(Vec::len) >= max {
            Some(t.fill(
                "event_create.problem_count_invalid",
                [("max", max.to_string())],
            ))
        } else if shared && plan.with(|plan| plan.shared > 0) {
            Some(t.text("problem_search.coordination_limit_error"))
        } else {
            None
        }
    });
    let change = move |event| {
        let on = event_target_checked(&event);
        draft.problems.update(|chosen| {
            chosen.retain(|other| *other != id);
            if on {
                chosen.push(id.clone());
            }
        });
    };
    let name = problem.name(t);
    let goals = problem.goals(t).to_vec();

    let description = problem.description(t).to_owned();
    let first = goals.first().cloned().map(|goal| {
        view! {
            <p class="short two">
                <strong>{t.at("problem_detail.section_learning_goals")} ": "</strong>
                {goal}
            </p>
        }
    });
    let goal = |goal: String| view! { <li>{goal}</li> };
    let goals = (!goals.is_empty()).then(|| {
        view! {
            <div>
                <strong>{t.at("problem_detail.section_learning_goals")}</strong>
                <ul>{goals.into_iter().map(goal).collect_view()}</ul>
            </div>
        }
    });
    let details = t.fill("event_create.problem_details", [("name", name.clone())]);
    let picker = view! {
        <span class="problem-pick">
            <label>
                <input type="checkbox" checked=on prop:checked=on
                    disabled=move || reason.with(Option::is_some) on:change=change />
                <span>{name}</span>
            </label>
            {move || on.get().then(|| view! {
                <span class="picked">{t.at("event_create.selected")}</span>
            })}
        </span>
    }
    .into_any();
    view! {
        <tenkacloud_ui::parts::ChallengeCard challenge=crate::problems::challenge(t,&problem) layout="choice" chosen=on picker=picker>
            {first}
            {move || reason.get().map(|why| view! { <p class="strong">{why}</p> })}
            <div class="problem-details">
                <More title=Signal::stored(details)>{goals} <Markdown source=description /></More>
            </div>
        </tenkacloud_ui::parts::ChallengeCard>
    }
}

/// The chosen problems, wherever they are in the list.
#[component]
fn Chosen(draft: Draft) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let items = move || {
        let one = |id: String| {
            let summary = offers.catalog.with(|catalog| {
                let problem = catalog.as_ref()?.find(&id)?;
                Some(problem.summary(t).to_owned())
            });
            let name = offers.name(t, &id);
            (id, name, summary.unwrap_or_default())
        };
        draft.problems.get().into_iter().map(one).collect()
    };
    let drop = move |id: String| {
        draft
            .problems
            .update(|chosen| chosen.retain(|other| *other != id));
    };
    view! { <Tokens items=Signal::derive(items) drop=drop /> }
}

#[component]
fn ProblemSet(draft: Draft, plan: Memo<Plan>) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let search = Search::default();
    // What the search by purpose has found. It narrows the list down further.
    let meant = RwSignal::new(None::<Vec<String>>);
    let page = RwSignal::new(1);
    let filtered = Memo::new(move |_| {
        offers.catalog.with(|catalog| {
            let problems = catalog.iter().flat_map(|catalog| &catalog.items);
            let found = problems.filter(|problem| search.finds(t, problem));
            found.cloned().collect::<Vec<_>>()
        })
    });
    let found = Memo::new(move |_| {
        page.set(1);
        let filtered = filtered.get();
        match meant.get() {
            None => filtered,
            Some(ids) => {
                let problem = |id: &String| filtered.iter().find(|one| one.id == *id).cloned();
                ids.iter().filter_map(problem).collect()
            }
        }
    });
    let pages = Memo::new(move |_| found.with(Vec::len).div_ceil(PAGE).max(1));
    let shown = Memo::new(move |_| {
        let from = (page.get().clamp(1, pages.get()) - 1) * PAGE;
        found.with(|found| {
            found
                .iter()
                .skip(from)
                .take(PAGE)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let matches = move |all: usize| {
        search.is_active().then(|| {
            let counts = [
                ("filtered", found.with(Vec::len).to_string()),
                ("total", all.to_string()),
            ];
            view! {
                <div class="row">
                    <span class="small">{t.fill("problem_search.match_count", counts)}</span>
                    <Button kind=Kind::Plain press=move |()| search.clear()>
                        {t.at("problem_search.clear_filters")}
                    </Button>
                </div>
            }
        })
    };
    let counted = move || {
        let count = draft.problems.with(Vec::len).to_string();
        let max = plan.with(|plan| plan.max_problems).to_string();
        t.fill(
            "event_create.problem_selection_count",
            [("count", count), ("max", max)],
        )
    };
    let shared = move || {
        plan.with(|plan| plan.shared > 0)
            .then(|| format!(" {}", t.text("problem_search.coordination_change")))
    };
    let cards = move || {
        let shown = shown.get();
        if shown.is_empty() {
            let empty = t.text("problem_search.empty_filtered");
            return view! { <Empty title=empty /> }.into_any();
        }
        let card = |problem| view! { <Card problem=problem draft=draft plan=plan /> };
        view! { <div class="cards">{shown.into_iter().map(card).collect_view()}</div> }.into_any()
    };
    let show = move |catalog: &Catalog| {
        let all = catalog.items.len();
        let has_shared = catalog.items.iter().any(Problem::is_shared);
        view! {
            <div class="stack m">
            <More title=t.at("problem_search.filter_label")>
            <PurposeSearch among=filtered found=meant />
            <Field
                label=t.at("problem_search.filter_label")
                about=t.at("problem_search.filter_description")
                group=true
            >
                <div class="stack xs">
                    <Line
                        text=search.text
                        kind="search"
                        label=t.text("problems.search_label")
                        example=t.at("problem_search.search_placeholder")
                    />
                    <div class="fields">
                        <Field label=t.at("card.theme_label")>
                            <Themes search=search empty=t.at("problem_search.tag_placeholder") />
                        </Field>
                        <Field label=t.at("card.difficulty_label")>
                            <Difficulties
                                search=search
                                empty=t.at("problem_search.difficulty_placeholder")
                            />
                        </Field>
                    </div>
                    <MoreFilters search=search />
                    {move || matches(all)}
                </div>
            </Field>
            </More>
            <Field
                label=t.at("event_create.use_problems_label")
                about=Signal::derive(counted)
                note=t.at("problem_search.selection_preserved")
                group=true
            >
                <div class="stack s">
                    {has_shared
                        .then(|| {
                            view! { <p>{t.at("problem_search.coordination_limit")} {shared}</p> }
                        })} <Chosen draft=draft /> {cards} <Pages page=page count=pages />
                </div>
            </Field>
            </div>
        }
    };
    view! {
        <Panel title=t.at("event_create.problemset_header")>
            <WithCatalog show=show />
            <LeftOut />
        </Panel>
    }
}

/// Why the chosen problems do not fit.
#[component]
fn Conflicts(draft: Draft, plan: Memo<Plan>) -> impl IntoView {
    let t = use_t();
    move || {
        let plan = plan.get();
        let (teams, problems) = (draft.rows.with(Vec::len), draft.problems.with(Vec::len));
        let max = |max: usize| [("max", max.to_string())];
        let mut conflicts = Vec::new();
        if teams * problems > plan.max_jobs {
            conflicts.push(t.fill("local_host.job_count_invalid", max(plan.max_jobs)));
        } else if problems > plan.max_problems {
            conflicts.push(t.fill("event_create.problem_count_invalid", max(plan.max_problems)));
        }
        if plan.shared > 1 {
            conflicts.push(t.text("problem_search.coordination_limit_error"));
        }
        let conflict = |conflict: String| {
            view! { <Notice tone=Tone::Bad>{conflict}</Notice> }
        };
        conflicts.into_iter().map(conflict).collect_view()
    }
}

/// The AWS accounts to put teams into, once they are known.
#[derive(Clone, Copy)]
struct Choices {
    accounts: RwSignal<Option<Vec<Account>>>,
    practice: RwSignal<Option<String>>,
    error: RwSignal<Option<String>>,
    loading: RwSignal<bool>,
}

impl Choices {
    fn new() -> Self {
        Self {
            accounts: RwSignal::default(),
            practice: RwSignal::new(None),
            error: RwSignal::default(),
            loading: RwSignal::default(),
        }
    }

    fn load(self) {
        let console = use_console();
        if self.loading.get_untracked() || console.config().region.is_none() {
            return;
        }
        self.loading.set(true);
        self.error.set(None);
        spawn_local(async move {
            match Accounts::ask(console).await {
                Ok(accounts) => {
                    self.practice.try_set(accounts.practice());
                    self.accounts.try_set(Some(accounts.usable()));
                }
                Err(failure) => drop(self.error.try_set(Some(failure.to_string()))),
            }
            self.loading.try_set(false);
        });
    }
}

#[component]
fn AccountNews(choices: Choices) -> impl IntoView {
    let t = use_t();
    let owner = Owner::current().expect("a component has an owner");
    let reload = Callback::new(move |()| owner.with(|| choices.load()));
    let again = move || {
        view! {
            <Button busy=choices.loading press=reload>
                {t.at("event_create.accounts_reload")}
            </Button>
        }
    };
    move || {
        if let Some(error) = choices.error.get() {
            return view! {
                <Notice tone=Tone::Bad title=t.at("event_create.accounts_load_error_header")>
                    {error}
                    <div>{again()}</div>
                </Notice>
            }
            .into_any();
        }
        match choices
            .accounts
            .with(|accounts| accounts.as_ref().map(Vec::is_empty))
        {
            None => view! {
                <Loading text=t.at("event_create.accounts_loading_header") />
            }
            .into_any(),
            Some(true) => view! {
                <Notice tone=Tone::Warning title=t.at("event_create.no_verified_header")>
                    <p>{t.at("event_create.no_verified_body")}</p>
                    <div class="row">
                        {again()}
                        <Link to="/competitor-accounts">
                            {t.at("event_create.go_to_competitor_accounts")}
                        </Link>
                    </div>
                </Notice>
            }
            .into_any(),
            Some(false) => ().into_any(),
        }
    }
}

#[component]
fn Divided(draft: Draft, plan: Memo<Plan>, expanded: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    // Nothing filled in yet is no mistake.
    let long = move |text: RwSignal<String>| {
        Signal::derive(move || {
            let length = text.with(|text| tenkacloud_core::js::length(text.trim()));
            let max = ("max", DIVISION_TEXT_MAX.to_string());
            (length > DIVISION_TEXT_MAX).then(|| t.fill("divisions.text_too_long", [max]))
        })
    };
    let rule = move |division: &'static str| {
        view! {
            <li>
                <strong>{t.text(&format!("divisions.name_{division}"))}</strong>
                ": "
                {t.text(&format!("divisions.rule_{division}"))}
            </li>
        }
    };
    let unfit = move || {
        let problems = plan.with(|plan| plan.undividable.join(", "));
        (!problems.is_empty()).then(|| {
            let text = t.fill("divisions.unsupported_problems", [("problems", problems)]);
            view! { <Notice tone=Tone::Bad>{text}</Notice> }
        })
    };
    let undecided = move || {
        let count = draft.undecided();
        (count > 0).then(|| {
            let count = ("count", count.to_string());
            view! { <p>{t.fill("divisions.unassigned_teams", [count])}</p> }
        })
    };
    view! {
        <More title=t.at("divisions.create_header") look=Fold::Frame expanded=expanded>
            <Check
                on=draft.divided
                change=move |on| draft.divided.set(on)
                about=t.at("divisions.create_description")
            >
                {t.at("divisions.create_enable")}
            </Check>
            {move || {
                draft
                    .divided
                    .get()
                    .then(|| {
                        view! {
                            <ul>{DIVISIONS.map(rule).collect_view()}</ul>
                            <div class="fields">
                                <Field
                                    label=t.at("divisions.agent_model")
                                    about=t.at("divisions.agent_model_description")
                                    wrong=long(draft.model)
                                >
                                    <div id="model"><Line text=draft.model /></div>
                                </Field>
                                <Field
                                    label=t.at("divisions.agent_budget")
                                    about=t.at("divisions.agent_budget_description")
                                    wrong=long(draft.budget)
                                >
                                    <div id="budget"><Line text=draft.budget /></div>
                                </Field>
                            </div>
                            <Notice>{t.at("divisions.unverified_note")}</Notice>
                            {unfit}
                            {undecided}
                        }
                    })
            }}
        </More>
    }
}

/// The name of a registration of another cloud, and whether there is one.
#[component]
fn Connection(row: Row, cloud: String) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let said = RwSignal::new(None::<&'static str>);
    let busy = RwSignal::new(false);
    let can_ask = CONNECTED.contains(&&*cloud);
    let cloud = StoredValue::new(cloud);
    let check = move |()| {
        let name = row.connection.get_untracked();
        busy.set(true);
        said.set(None);
        spawn_local(async move {
            let cloud = cloud.get_value();
            let at = path(["admin", "team-cloud-credentials", &cloud, &name]);
            let known = console.send::<Value>(Call::get(at)).await;
            let text = match known.map(|known| known["registered"] == true) {
                Ok(true) => "event_create.credential_registered",
                Ok(false) => "event_create.credential_unregistered",
                Err(_) => "event_create.check_credential_failed",
            };
            // The answer is about the name that was asked for.
            if row.connection.try_get_untracked() == Some(name) {
                said.try_set(Some(text));
            }
            busy.try_set(false);
        });
    };
    let wrong = Signal::derive(move || !row.connection.with(|name| is_slug(name)));
    let label = t.fill(
        "event_create.col_non_aws_credential",
        [("provider", cloud.get_value())],
    );
    view! {
        <div class="stack xxs">
            <Line
                text=row.connection
                label=label
                wrong=wrong
                change=move |_: String| said.set(None)
            />
            {can_ask
                .then(|| {
                    view! {
                        <Button kind=Kind::Plain off=wrong busy=busy press=check>
                            {t.at("event_create.check_credential")}
                        </Button>
                    }
                })}
            <span class="small" role="status">
                {move || said.get().map(|said| t.text(said))}
            </span>
        </div>
    }
}

#[component]
fn Destinations(
    draft: Draft,
    plan: Memo<Plan>,
    choices: Choices,
    connect: Memo<bool>,
) -> impl IntoView {
    let t = use_t();
    let amazon = Memo::new(move |_| {
        plan.with(|plan| plan.amazon)
            && !choices.accounts.with(|accounts| {
                accounts.as_deref().is_some_and(|a| {
                    a.len() == 1
                        && uses_practice(&draft.input(), a, choices.practice.get().as_deref())
                })
            })
    });
    let clouds = Memo::new(move |_| plan.with(|plan| plan.clouds.clone()));
    let options = Memo::new(move |_| {
        let option = |account: &Account| {
            let place = format!("{} · {}", account.name(), account.region);
            (account.key(), place)
        };
        let accounts = choices.accounts.get().unwrap_or_default();
        accounts.iter().map(option).collect::<Vec<_>>()
    });
    let none = Memo::new(move |_| options.with(Vec::is_empty));
    let hosting = Memo::new(move |_| {
        let accounts = choices.accounts.get().unwrap_or_default();
        amazon.get() && draft.is_beside_the_host(&accounts)
    });
    let account = move |row: Row, number: String| {
        let empty = Signal::derive(move || {
            t.text(if none.get() {
                "event_create.no_verified_helper"
            } else {
                "event_create.select_verified_placeholder"
            })
        });
        let label = format!("{} {number}", t.text("event_create.col_aws_account"));
        view! {
                <Choice
                    options=options
                    chosen=row.account
                    choose=move |key| row.account.set(key)
                    label=label
                    empty=empty
                    off=none
                />

        }
    };
    let show = move || amazon.get() || !clouds.with(Vec::is_empty);
    let row = move |(i, row): (usize, Row)| {
        let number = (i + 1).to_string();
        let label = move || row.slug.get();
        view! {
            <div class="stack xxs">
                <strong>{label}</strong>
                {move || amazon.get().then(||view!{<div id=format!("account-{i}")>{account(row,number.clone())}</div>})}
                <div id=format!("credential-{i}")>
                    {move || clouds.get().into_iter().map(|cloud|view!{<Connection row=row cloud=cloud />}).collect_view()}
                </div>
            </div>
        }
    };
    move || {
        show().then(||view!{
        <Panel title=t.at("event_create.destination") about=t.at("event_create.teams_description")>
            <div id="connect" tabindex="-1">
                {move || amazon.get().then(||view!{<AccountNews choices=choices />})}
                {move || (primary(Step::Form{needs_account:connect.get()})==Action::Connect).then(||view!{<crate::accounts::AccountsPage />})}
            </div>
            {move || hosting.get().then(|| view! { <HostingAccount /> })}
            <div class="fields">{move || draft.rows.get().into_iter().enumerate().map(row).collect_view()}</div>
        </Panel>
    })
    }
}

#[component]
fn Teams(draft: Draft, plan: Memo<Plan>) -> impl IntoView {
    let t = use_t();
    let division = move |row: Row, number: String| {
        let name = |name: &str| (name.to_owned(), t.text(&format!("divisions.name_{name}")));
        let options = Signal::stored(DIVISIONS.map(name).to_vec());
        view! { <Choice options=options chosen=row.division choose=move |division| row.division.set(division)
        label=t.fill("divisions.col_division_aria", [("row", number)]) empty=t.at("divisions.select_placeholder") /> }
    };
    let row = move |(number, row): (usize, Row)| {
        let number = number + 1;
        let label = t.fill(
            "event_create.col_internal_slug_aria",
            [("row", number.to_string())],
        );
        let wrong = Signal::derive(move || !row.slug.with(|slug| is_slug(slug)));
        view! {
            <div class="fields">
                <div id=format!("slug-{}",number)><Field label=label><Line text=row.slug example="team-1" wrong=wrong /></Field></div>
                <div id=format!("division-{}",number)>{move || draft.divided.get().then(||division(row,number.to_string()))}</div>
            </div>
        }
    };
    let settings = move || {
        draft
            .rows
            .get()
            .into_iter()
            .enumerate()
            .map(row)
            .collect_view()
    };
    let title = move || {
        let count = draft.rows.with(Vec::len).to_string();
        t.fill("event_create.teams_header", [("count", count)])
    };
    let about = move || {
        t.text(if plan.with(|p| p.amazon || !p.clouds.is_empty()) {
            "event_create.team_settings"
        } else {
            "event_create.teams_description_local"
        })
    };
    let twins = Memo::new(move |_| draft.has_twins());
    let unnamed = Memo::new(move |_| draft.slugs().iter().any(|slug| !is_slug(slug)));
    view! {
        <Panel title=Signal::derive(title) about=Signal::derive(about)>
            {move || t.fill("event_create.team_ids_automatic",[("count",draft.rows.with(Vec::len).to_string())])}
            {move || {
                twins
                    .get()
                    .then(|| {
                        view! {
                            <Notice tone=Tone::Bad>
                                {t.at("event_create.duplicate_slug_error")}
                            </Notice>
                        }
                    })
            }}
            {move || {
                unnamed
                    .get()
                    .then(|| {
                        view! {
                            <Notice tone=Tone::Bad>{t.at("event_create.team_id_invalid")}</Notice>
                        }
                    })
            }}
            {settings}
        </Panel>
    }
}

/// The event is there: its keys are shown once, and its environments can be set up.
#[component]
fn Created(created: RwSignal<Option<Event>>, automatic: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let deployment = StoredValue::new(Pending::default());
    let invited = RwSignal::new(false);
    let preparing = RwSignal::new(false);
    let leave = move || {
        if let Some(event) = created.get_untracked() {
            router.go(&format!("/{}", path(["events", &event.event_id])));
        }
    };
    let deploy = move |()| {
        let Some(event) = created.get_untracked() else {
            return;
        };
        let id = event.event_id;
        let body = json!({});
        let key = deployment
            .try_update_value(|pending| pending.key(&id, &body, || browser::random_hex(16)))
            .unwrap_or_default();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let call = Call::post(path(["events", &id, "deploy"]));
            let sent = console.tell(call.json(body).operation(key.clone())).await;
            busy.try_set(false);
            match sent {
                Ok(()) => {
                    deployment.update_value(|pending| pending.done(&key));
                    preparing.set(true);
                }
                // The keys are nowhere else, so the dialog stays.
                Err(failure) => drop(error.try_set(Some(failure.to_string()))),
            }
        });
    };
    Effect::new(move || {
        if created.with(Option::is_some) && automatic.get_untracked() {
            deploy(());
        }
    });
    let teams = move || -> Vec<Team> {
        let teams = created.with(|event| event.as_ref().map(|event| event.teams.clone()));
        teams.unwrap_or_default()
    };
    let copied = RwSignal::new(false);
    let copying = RwSignal::new(false);
    let invitation = move || {
        let teams = teams();
        if !console.team_keys() {
            return view! {
                <Notice title=t.at("members.invite_next_header")>
                    {t.at("members.invite_next_body")}
                </Notice>
            }
            .into_any();
        }
        let distribution = created.with(|value| {
            value
                .as_ref()
                .filter(|event| {
                    !event.local_play && teams.iter().any(|team| team.team_login_key.is_some())
                })
                .map(|event| view! {<crate::invites::Distribution id=event.event_id.clone()/>})
        });
        let access = teams.clone();
        let details = view! {
            <More title=t.at("event_create.access_details")>
                <LoginKeys teams=access.clone() />
                <AgentKeys teams=access />
            </More>
        };
        let single = teams.len() == 1;
        let copy = move |()| {
            if copying.get_untracked() {
                return;
            }
            let Some(text) = crate::keys::invitation_text(console, &teams) else {
                error.set(Some(t.text("event_create.copy_failed")));
                return;
            };
            copying.set(true);
            spawn_local(async move {
                if browser::copy(&text).await {
                    copied.try_set(true);
                    error.try_set(None);
                } else {
                    error.try_set(Some(t.text("event_create.copy_failed")));
                }
                copying.try_set(false);
            });
        };
        let text = if single {
            "event_create.copy_link"
        } else {
            "event_create.copy_links"
        };
        view! {
            {move || if copied.get() {
                view! { <p role="status">{t.at("event_create.links_copied")}</p> }.into_any()
            } else {
                view! { <Button kind=Kind::Primary busy=copying press=copy.clone()>{t.at(text)}</Button> }.into_any()
            }}
            {distribution}
            {details}
        }.into_any()
    };
    let proceed = move |()| {
        if invited.get_untracked() {
            leave()
        } else {
            invited.set(true)
        }
    };
    let actions = move || {
        let choice = primary(Step::Created {
            needs_confirmation: !preparing.get()
                && (!automatic.get() || error.with(Option::is_some)),
            invited: invited.get(),
            needs_copy: console.team_keys() && !copied.get(),
        });
        if choice == Action::Prepare {
            return view! {
                <Button kind=Kind::Primary off=console.read_only() busy=busy press=deploy>
                    {t.at("event_create.deploy_modal_now")}
                </Button>
            }
            .into_any();
        }
        let copying_links = choice == Action::Copy;
        let kind = if copying_links {
            Kind::Normal
        } else {
            Kind::Primary
        };
        let label = if choice != Action::Invite {
            "event_create.continue_event"
        } else {
            "event_create.invite_people"
        };
        view! { <Button kind=kind press=proceed>{t.at(label)}</Button> }.into_any()
    };
    let failed = move || {
        error.get().map(|error| {
            let title = if invited.get() {
                "event_create.access_details"
            } else {
                "event_create.deploy_failed_header"
            };
            view! {
                <Notice tone=Tone::Bad title=t.at(title)>
                    {error}
                </Notice>
            }
        })
    };
    view! {
        <Dialog
            title=t.at("event_create.deploy_modal_header")
            open=Signal::derive(move || created.with(Option::is_some))
            close=move |()| {
                if !busy.get_untracked() {
                    leave();
                }
            }
            wide=true
        >
            <div class="stack">
                {move || invited.get().then(invitation)}
                {move || (!automatic.get() && !preparing.get()).then(|| view! {
                    <Notice title=t.at("event_create.deploy_modal_alert_header")>
                        {t.at("event_create.deploy_modal_alert_body")}
                    </Notice>
                })}
                {failed}
                <Foot>
                    {move || (!invited.get()).then(|| view! {
                        <Button off=busy press=move |()| leave()>
                            {t.at("event_create.deploy_modal_later")}
                        </Button>
                    })}
                    {actions}
                </Foot>
            </div>
        </Dialog>
    }
}

/// Lets CTFd judge the answers, where this server has problems for that at all.
#[component]
fn Outside(draft: Draft, plan: Memo<Plan>, expanded: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let offers = Memo::new(move |_| plan.with(|plan| plan.offers_ctfd));
    let wrong = Memo::new(move |_| {
        let names = plan.with(|plan| plan.not_for_ctfd.join(", "));
        (draft.ctfd.get() && !names.is_empty()).then_some(names)
    });
    let warning = move || {
        let names = [("problems", wrong.get()?)];
        let text = t.fill("local_host.ctfd_scoring_wrong", names);
        Some(view! { <Notice tone=Tone::Warning>{text}</Notice> })
    };
    move || {
        offers.get().then(|| {
            view! {
                <More title=t.at("event_create.advanced_scoring") look=Fold::Frame expanded=expanded>
                    <Check
                        on=draft.ctfd
                        change=move |on| draft.ctfd.set(on)
                        about=t.at("local_host.ctfd_scoring_description")
                    >
                        {t.at("local_host.ctfd_scoring")}
                    </Check>
                    {warning}
                </More>
            }
        })
    }
}

#[component]
pub fn NewEvent(#[prop(optional)] ctfd_setup: bool) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let offers = use_offers();
    let draft = Draft::new();
    let choices = Choices::new();
    Effect::new(move || choices.load());
    let plan = Memo::new(move |_| {
        let teams = draft.rows.with(Vec::len);
        let chosen = draft.problems.get();
        let plan = |catalog: &Catalog| Plan::of(t, catalog, &chosen, teams);
        let plan = offers.catalog.with(|catalog| catalog.as_ref().map(plan));
        plan.unwrap_or_default()
    });
    Effect::new(move || {
        if !plan.with(|plan| plan.amazon) {
            return;
        }
        let accounts = choices.accounts.get().unwrap_or_default();
        if let Some(key) = only_account(&accounts) {
            for row in draft.rows.get() {
                if row.account.get_untracked() != key {
                    row.account.set(key.clone());
                }
            }
        }
    });
    let connect = Memo::new(move |_| {
        plan.with(|p| p.amazon)
            && choices
                .accounts
                .with(|a| a.as_ref().is_some_and(Vec::is_empty))
    });
    Effect::new(move || {
        let owner = Owner::current().expect("effect owner");
        browser::every(5000, move || {
            if connect.get_untracked() {
                owner.with(|| choices.load())
            }
        });
    });
    let need = Memo::new(move |_| {
        let input = draft.input();
        plan.with(|p| {
            choices
                .accounts
                .with(|a| missing(&input, p, a.as_deref().unwrap_or_default()))
        })
    });
    let settings = RwSignal::new(false);
    let divisions = RwSignal::new(false);
    let scoring = RwSignal::new(false);
    Effect::new(move || {
        if let Some(field) = need.get().filter(|f| f.settings()) {
            settings.set(true);
            if matches!(field, Missing::Divided | Missing::Model | Missing::Budget) {
                divisions.set(true)
            }
            if field == Missing::Scoring {
                scoring.set(true)
            }
        }
    });
    let ready = Memo::new(move |_| console.may_change() && need.get().is_none());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let created = RwSignal::new(None::<Event>);
    let automatic = RwSignal::new(false);
    let creation = StoredValue::new(Pending::default());
    let submit = move |()| {
        if busy.get_untracked() || !ready.get_untracked() {
            return;
        }
        let accounts = choices.accounts.get_untracked().unwrap_or_default();
        automatic.set(untrack(|| {
            plan.with(|p| {
                p.clouds.is_empty()
                    && (!p.amazon
                        || uses_practice(
                            &draft.input(),
                            &accounts,
                            choices.practice.get().as_deref(),
                        ))
            })
        }));
        let body = untrack(|| plan.with(|plan| draft.body(plan, &accounts)));
        // The same event sent twice, because an answer got lost, is made once.
        let key = creation
            .try_update_value(|pending| pending.key("", &body, || browser::random_hex(16)))
            .unwrap_or_default();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let call = Call::post("events").json(body).operation(key.clone());
            match console.send::<Event>(call).await {
                Ok(event) => {
                    creation.update_value(|pending| pending.done(&key));
                    created.try_set(Some(event));
                }
                Err(failure) => drop(error.try_set(Some(failure.to_string()))),
            }
            busy.try_set(false);
        });
    };
    let summary = move || {
        let problems = draft.problems.with(Vec::len).to_string();
        let teams = draft.rows.with(Vec::len).to_string();
        t.fill(
            "event_create.selection_summary",
            [("problems", problems), ("teams", teams)],
        )
    };
    let can_divide = move || {
        draft.divided.get()
            || (!draft.problems.with(Vec::is_empty) && plan.with(|p| p.undividable.is_empty()))
    };
    let can_use_ctfd = move || {
        draft.ctfd.get()
            || (!draft.problems.with(Vec::is_empty) && plan.with(|p| p.not_for_ctfd.is_empty()))
    };
    let next = move || {
        let Some(field) = need.get() else {
            return view! {<span>{summary()}</span>}.into_any();
        };
        let (key, id) = field.field();
        let jump = move |_| {
            if field.settings() {
                settings.set(true)
            }
            if matches!(field, Missing::Model | Missing::Budget | Missing::Divided) {
                divisions.set(true)
            }
            if field == Missing::Scoring {
                scoring.set(true)
            }
            let id = id.clone();
            request_animation_frame(move || {
                if let Some(root) = browser::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id(&id))
                {
                    root.scroll_into_view();
                    browser::focus(&root, "input:not(:disabled),button:not(:disabled),a");
                }
            });
        };
        view! {<button type="button" class="bare" on:click=jump>{t.text(key)}</button>}.into_any()
    };
    view! {
        <Title text=t.at("event_create.title") about=t.at("event_create.description") />
        <div id="name"><Basics draft=draft /></div>
        <div id="problems"><ProblemSet draft=draft plan=plan /></div>
        <Destinations draft=draft plan=plan choices=choices connect=connect />
        <Conflicts draft=draft plan=plan />
        <More title=t.at("event_create.more_settings") expanded=settings>
            <div id="count"><TeamCount draft=draft plan=plan /></div>
            <div id="divided">{move || can_divide().then(|| view! { <Divided draft=draft plan=plan expanded=divisions /> })}</div>
            <Teams draft=draft plan=plan />
            <div id="scoring">{move || (ctfd_setup && can_use_ctfd()).then(|| view! { <Outside draft=draft plan=plan expanded=scoring /> })}</div>
        </More>
        {move || {
            error
                .get()
                .map(|error| {
                    view! {
                        <Notice tone=Tone::Bad title=t.at("event_create.error_header")>
                            {error}
                        </Notice>
                    }
                })
        }}
        <div class="form-end">
            <span class="small">{next}</span>
            <div class="row">
                <Button press=move |()| router.go("/events")>{t.at("event_create.cancel")}</Button>
                {move || view! { <Button
                    kind=if primary(Step::Form{needs_account:connect.get()})==Action::Connect {Kind::Normal} else {Kind::Primary}
                    off=Signal::derive(move || !ready.get() || created.with(Option::is_some))
                    busy=busy
                    press=submit
                >
                    {t.at("event_create.submit")}
                </Button> }}
            </div>
        </div>
        <Created created=created automatic=automatic />
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen};

    fn known() -> Catalog {
        catalog(vec![
            problem("web", json!({ "supportsCtfd": true })),
            problem("aws", json!({ "runtime": "cloudformation" })),
            problem(
                "both",
                json!({ "runtime": "composite", "providers": ["aws", "gcp"] }),
            ),
            problem(
                "duel",
                json!({ "runtime": "coordination", "supportsDivisions": true }),
            ),
            problem("race", json!({ "runtime": "coordination" })),
        ])
    }

    fn plan(t: T, draft: Draft) -> Plan {
        let chosen = draft.problems.get();
        Plan::of(t, &known(), &chosen, draft.rows.with(Vec::len))
    }

    #[test]
    fn names_of_teams_are_what_the_server_takes() {
        assert!(is_slug("team-1") && is_slug("a") && is_slug(&"a".repeat(40)));
        for wrong in ["", "-a", "a-", "Team", "a b", "チーム", &"a".repeat(41)] {
            assert!(!is_slug(wrong), "{wrong}");
        }
    }

    #[test]
    fn one_required_field_for_each_draft() {
        let account = |id: &str, hosting: bool| {
            serde_json::from_value::<Account>(json!({"awsAccountId":id,"region":"r","competitorRoleName":"R","hostingAccount":hosting,"verified":true})).unwrap()
        };
        let a = account("111111111111", true);
        let b = account("222222222222", false);
        assert_eq!(only_account(&[]), None);
        for one in [&a, &b] {
            assert_eq!(only_account(std::slice::from_ref(one)), Some(one.key()));
        }
        let mut unverified = a.clone();
        unverified.verified = false;
        assert_eq!(only_account(&[unverified]), None);
        let both = [a, b];
        assert_eq!(only_account(&both), None);
        screen(|shown| {
            let draft = Draft::new();
            let check =
                |accounts: &[Account]| missing(&draft.input(), &plan(shown.t, draft), accounts);
            assert_eq!(check(&[]), Some(Missing::Name));
            draft.name.set("Cup".into());
            assert_eq!(check(&[]), Some(Missing::Problems));
            draft.problems.set(vec!["aws".into()]);
            assert_eq!(check(&[]), Some(Missing::Connect));
            draft.resize(3);
            draft.count.set("3".into());
            for (i, row) in draft.rows.get().iter().enumerate() {
                assert_eq!(check(&both), Some(Missing::Account(i)));
                row.account.set(both[i % 2].key());
            }
            assert_eq!(check(&both), None);
            let key = both[1].key();
            let practice = Some(key.as_str());
            assert!(!uses_practice(&draft.input(), &both, practice));
            for row in draft.rows.get() {
                row.account.set(key.clone());
            }
            assert!(uses_practice(&draft.input(), &both, practice));
            assert!(!uses_practice(&draft.input(), &both, None));
            assert!(!uses_practice(&draft.input(), &both[..1], practice));
            draft.rows.get()[0].account.set(both[0].key());
            assert_eq!(check(&both[1..]), Some(Missing::Account(0)));
            draft.rows.get()[2].slug.set("team-1".into());
            assert_eq!(check(&both), Some(Missing::Slug(2)));
            draft.count.set("".into());
            assert_eq!(check(&both), Some(Missing::Count));
        });
    }

    #[test]
    fn is_ready_when_everything_fits() {
        screen(|shown| {
            let t = shown.t;
            let draft = Draft::new();
            let ready = || draft.is_ready(&plan(t, draft));
            draft.name.set("Cup".into());
            assert!(!ready());
            draft.problems.set(vec!["web".into()]);
            assert!(ready());
            // Keeps what is filled in when the number of teams changes.
            draft.rows.with(|rows| rows[0].slug.set("red".into()));
            draft.resize(3);
            draft.count.set("3".into());
            assert_eq!(draft.slugs(), ["red", "team-2", "team-3"]);
            assert!(ready());
            draft.rows.with(|rows| rows[2].slug.set("red".into()));
            assert!(draft.has_twins() && !ready());
            draft.resize(2);
            draft.count.set(String::new());
            assert!(!ready());
            draft.count.set("2".into());
            assert!(ready());
            draft.problems.set(vec!["duel".into(), "race".into()]);
            assert!(!ready());
            draft.name.set("x".repeat(121));
            draft.problems.set(vec!["web".into()]);
            assert!(!ready());
        });
    }

    #[test]
    fn every_team_gets_a_place_in_each_cloud() {
        screen(|shown| {
            let t = shown.t;
            let draft = Draft::new();
            draft.name.set("Cup".into());
            draft.problems.set(vec!["both".into(), "web".into()]);
            let made = plan(t, draft);
            assert!(made.amazon && made.clouds == ["gcp"] && !draft.is_ready(&made));
            let account = json!({
                "awsAccountId": "111111111111", "region": "r", "competitorRoleName": "R", "verified": true,
                "simulatorAuthority": { "authorityId": "a", "generation": 1 },
            });
            let account: Account = serde_json::from_value(account).expect("an account");
            draft.rows.with(|rows| rows[0].account.set(account.key()));
            assert_eq!(
                missing(&draft.input(), &made, std::slice::from_ref(&account)),
                None
            );
            let mut accounts = [account.clone()];
            assert!(!draft.is_beside_the_host(&accounts));
            accounts[0].hosting_account = true;
            assert!(draft.is_beside_the_host(&accounts));
            draft.ctfd.set(true);
            // CTFd cannot judge problems of a cloud.
            assert_eq!(
                missing(&draft.input(), &made, &accounts),
                Some(Missing::Scoring)
            );
            assert_eq!(
                draft.body(&made, &[account]),
                json!({
                    "name": "Cup", "scoringAuthority": "ctfd",
                    "teams": [{
                        "internalSlug": "team-1", "awsAccountId": "111111111111",
                        "simulatorAuthority": { "authorityId": "a", "generation": 1 },
                        "nonAwsCredentialTeamSlug": "team-1",
                    }],
                    "problems": [{ "problemId": "both" }, { "problemId": "web" }],
                })
            );
        });
    }

    #[test]
    fn ctfd_is_offered_only_where_it_can_judge() {
        screen(|shown| {
            let draft = Draft::new();
            draft.name.set("Cup".into());
            draft.problems.set(vec!["web".into()]);
            draft.ctfd.set(true);
            assert!(draft.is_ready(&plan(shown.t, draft)));
            draft.problems.set(vec!["web".into(), "race".into()]);
            let wrong = plan(shown.t, draft);
            assert!(!draft.is_ready(&wrong));
            let page = |plan: Plan| {
                let plan = Memo::new(move |_| plan.clone());
                view! { <Outside draft=draft plan=plan expanded=RwSignal::new(false) /> }.to_html()
            };
            assert!(page(wrong).contains("CTFd では採点できません: Problem race"));
            draft.ctfd.set(false);
            assert!(draft.is_ready(&plan(shown.t, draft)));
            // A server on a cloud runs no Docker, and CTFd could not reach it.
            let none = catalog(vec![problem("aws", json!({ "runtime": "cloudformation" }))]);
            assert_eq!(
                page(Plan::of(shown.t, &none, &[], 1))
                    .matches("CTFd")
                    .count(),
                0
            );
        });
    }

    #[test]
    fn divisions_need_problems_for_them_and_a_choice_of_each_team() {
        screen(|shown| {
            let t = shown.t;
            let draft = Draft::new();
            draft.name.set("Cup".into());
            draft.problems.set(vec!["web".into()]);
            draft.divided.set(true);
            draft.model.set(" M ".into());
            draft.budget.set("10 USD".into());
            draft.rows.with(|rows| rows[0].division.set("ai".into()));
            assert_eq!(plan(t, draft).undividable, ["Problem web"]);
            assert!(!draft.is_ready(&plan(t, draft)));
            draft.problems.set(vec!["duel".into()]);
            let made = plan(t, draft);
            assert!(draft.is_ready(&made));
            let body = draft.body(&made, &[]);
            assert_eq!(
                body["divisions"],
                json!({ "agentModel": "M", "agentBudget": "10 USD" })
            );
            assert_eq!(body["teams"][0]["division"], "ai");
            draft.rows.with(|rows| rows[0].division.set(String::new()));
            assert!(draft.undecided() == 1 && !draft.is_ready(&made));
        });
    }

    #[test]
    fn picking_a_problem_keeps_the_card_and_replaces_only_its_link() {
        screen(|shown| {
            let draft = Draft::new();
            let plan = Memo::new(move |_| plan(shown.t, draft));
            let card = || {
                let problem = known().find("race").unwrap().clone();
                view! {<Card problem=problem draft=draft plan=plan />}.to_html()
            };
            let html = card();
            let heading = html.split("</h3>").next().unwrap();
            assert!(heading.contains("Problem race") && heading.contains("checkbox"));
            assert_eq!(html.matches("type=\"checkbox\"").count(), 1);
            assert!(!html.contains("href=\"/problems/race\""));
            for text in ["Short.", "A goal.", "web", "詳細を見る"] {
                assert!(html.contains(text), "{text}");
            }
            draft.problems.set(vec!["duel".into()]);
            let blocked = card();
            assert!(blocked.contains("disabled"));
            assert!(blocked.contains("対戦型の Battle は 1 つだけ選べます"));
            draft.problems.set(vec!["race".into()]);
            let picked = card();
            assert!(picked.contains("選択中") && picked.contains("checked"));
        });
    }

    #[test]
    fn shows_the_form_with_what_the_server_offers() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            offers.catalog.set(Some(known()));
            let page = view! { <NewEvent /> }.to_html();
            assert!(page.contains("Problem web") && page.contains("1〜40"));
        });
    }
}
