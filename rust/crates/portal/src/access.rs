//! Access to the AWS account of a problem, or the way to another cloud.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::browser::{self, Tab, clock, open_apart};
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Back, Button, Copy, Empty, External, Kind, Loading, Notice, Pairs, Snippet, Status, Step,
    Title, Tone,
};
use tenkacloud_ui::router::{Link, use_router};

use crate::cli::Credentials;
use crate::division::ReadOnly;
use crate::model::Problem;
use crate::problems::name;
use crate::state::{Portal, use_portal};

const PLACE: &str = "/tools/sso";

/// The screen with the ways into the account of one problem.
pub fn address(job: &str) -> String {
    format!("{PLACE}/{}", path([job]))
}

/// Whether the path is that screen, for one problem or for all.
pub fn is_here(at: &str) -> bool {
    at.strip_prefix(PLACE)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn provider_name(provider: &str) -> &str {
    match provider {
        "aws" => "AWS",
        "native" => "TenkaCloud",
        "sakura" => "Sakura Cloud",
        "azure" => "Azure",
        "gcp" => "Google Cloud",
        other => other,
    }
}

/// Where people sign in to a cloud themselves. A problem never chooses this address.
fn sign_in_page(problem: &Problem) -> Option<&'static str> {
    let listed = problem.access_capabilities.as_ref()?;
    if !listed.iter().any(|name| name == "external-portal") {
        return None;
    }
    match problem.provider() {
        "gcp" => Some("https://console.cloud.google.com/"),
        "azure" => Some("https://portal.azure.com/"),
        "sakura" => Some("https://secure.sakura.ad.jp/cloud/"),
        _ => None,
    }
}

fn explain(t: T, failure: &Failure) -> String {
    let part = |name: &str| {
        let part = failure.detail(name).and_then(serde_json::Value::as_str);
        part.unwrap_or_default().to_owned()
    };
    match failure.reason() {
        Some("assume_role_failed") => {
            let (reason, operation) = (part("reason"), part("operation"));
            if operation.is_empty() || operation == "sts:AssumeRole" {
                let stage = t.text(&format!("sso_credentials.cli.stage_{}", part("stage")));
                let values = [("stage", stage), ("reason", reason)];
                t.fill("sso_credentials.cli.assume_role_failed", values)
            } else {
                let values = [("operation", operation), ("reason", reason)];
                t.fill("sso_credentials.cli.operation_failed", values)
            }
        }
        Some("not_ready") => t.text("sso_credentials.error_not_ready"),
        Some("scoring_not_started") => t.text("sso_credentials.closed_before"),
        Some("scoring_ended") => t.text("sso_credentials.closed_after"),
        Some("scoring_locked") => t.text("sso_credentials.closed_locked"),
        Some("console_unavailable") => t.text("sso_credentials.error_unsupported"),
        _ => t.text("sso_credentials.error_generic"),
    }
}

/// Opens the console of AWS.
#[derive(Clone, Copy)]
pub struct Console {
    portal: Portal,
    /// The job whose console is being opened, and the output that names the page.
    opening: RwSignal<Option<(String, Option<String>)>>,
    pub error: RwSignal<Option<String>>,
}

impl Console {
    pub fn new(portal: Portal) -> Self {
        Self {
            portal,
            opening: RwSignal::new(None),
            error: RwSignal::new(None),
        }
    }

    pub fn open(self, t: T, job: &str) {
        self.open_at(t, job, None);
    }

    /// Opens the page that an output of the environment names, with the rights of its problem.
    /// The browser may be signed in for another one.
    pub fn open_at(self, t: T, job: &str, output: Option<String>) {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SignIn {
            login_url: String,
        }
        if self.opening.with_untracked(Option::is_some) {
            return;
        }
        if let Some(why) = self.portal.closed() {
            self.error.set(Some(t.text(why)));
            return;
        }
        let problem = self.portal.problem(job);
        let Some(problem) = problem.filter(|problem| problem.allows("console")) else {
            let why = t.text("sso_credentials.aws_access_unavailable");
            self.error.set(Some(why));
            return;
        };
        // The console of the Simulator belongs to this computer, so its tab opens at once.
        let mut tab = None;
        if problem.in_simulator() {
            tab = Tab::open();
            if tab.is_none() {
                let why = t.text("sso_credentials.console_popup_blocked");
                self.error.set(Some(why));
                return;
            }
        }
        self.error.set(None);
        self.opening
            .set(Some((problem.job_id.clone(), output.clone())));
        spawn_local(async move {
            let call = Call::get("portal/me/console-signin-url").query("jobId", &problem.job_id);
            let call = match output {
                Some(output) => call.query("output", &output),
                None => call,
            };
            let answer = self.portal.api().send::<SignIn>(call).await;
            match self.portal.check(answer) {
                Ok(SignIn { login_url }) => match tab {
                    Some(tab) => tab.show(&login_url),
                    None => open_apart(&login_url),
                },
                Err(failure) => {
                    let _ = self.error.try_set(Some(explain(t, &failure)));
                }
            }
            let _ = self.opening.try_set(None);
        });
    }

    /// Why nothing opened.
    pub fn trouble(self, t: T) -> impl IntoView {
        move || {
            self.error.get().map(|error| {
                view! {
                    <Notice
                        tone=Tone::Bad
                        title=t.text("sso_credentials.open_failed_header")
                        close=Callback::new(move |()| self.error.set(None))
                    >
                        {error}
                    </Notice>
                }
            })
        }
    }
}

/// A page of the console of AWS that somebody else's problem named.
#[component]
pub fn ConsolePage(console: Console, job: String, output: String) -> impl IntoView {
    let t = use_t();
    let page = StoredValue::new((job.clone(), Some(output.clone())));
    let busy = Signal::derive(move || {
        console
            .opening
            .with(|opening| *opening == Some(page.get_value()))
    });
    let off = Signal::derive(move || console.opening.with(Option::is_some) && !busy.get());
    let press = move |()| console.open_at(t, &job, Some(output.clone()));
    view! {
        <Button icon=svg::EXTERNAL off=off busy=busy press=press>
            {t.at("problem_panel.open_in_aws")}
        </Button>
    }
}

/// The way from here to the problem that somebody came from.
#[component]
pub fn Return() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let problem = Memo::new(move |_| {
        let parts = router.parts();
        portal.view.with(|view| {
            let problems = &view.as_ref()?.problems;
            let problem = match (parts.get(2), &problems[..]) {
                (Some(job), _) => problems.iter().find(|problem| problem.job_id == *job)?,
                // One's own run has no other.
                (None, [only]) => only,
                (None, _) => return None,
            };
            Some(problem.job_id.clone())
        })
    });
    move || {
        problem.get().map(|job| {
            let text = t.text("sso_credentials.return");
            let press = move |()| {
                router.go(&crate::problems::address(&job));
                // Whoever comes back from there has something to answer with.
                // It waits until the page stands at its beginning.
                request_animation_frame(|| {
                    request_animation_frame(|| browser::reveal_part("activity"));
                });
            };
            view! { <Back text=text press=press /> }
        })
    }
}

/// The ways into the account of a problem in AWS. Both are always there to be seen, and one that
/// this problem does not have says so.
#[component]
fn Aws(problem: Problem, console: Console) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let (opens, commands) = (problem.allows("console"), problem.allows("cli-credentials"));
    let in_page = portal.config().in_page;
    let job = StoredValue::new(problem.job_id.clone());
    let opening = move || console.opening.get();
    let busy = Signal::derive(move || opening() == Some((job.get_value(), None)));
    let off = Signal::derive(move || opening().is_some() && !busy.get());
    let outputs = problem.stack_outputs.iter();
    let pages = outputs.filter(|(_, address)| crate::links::is_aws_page(&problem, address));
    let pages = pages
        .filter_map(|(name, _)| Some((crate::problem::called(&problem, name, t)?, name.clone())));
    let pages: Vec<(String, String)> = pages.collect();
    let pages = StoredValue::new(pages);
    let closed = Memo::new(move |_| portal.closed());
    let account = problem.aws_account_id.clone().unwrap_or_default();
    let region = problem.region.clone().unwrap_or_default();
    let items = move || {
        let code = |text: &String| view! { <code>{text.clone()}</code> }.into_any();
        vec![
            (t.text("sso_credentials.label_aws_account"), code(&account)),
            (t.text("problem_panel.region_label"), code(&region)),
        ]
    };
    // The texts of the problems call these pages by their names, under this heading.
    let named = move || {
        let page = |(called, name): (String, String)| {
            let page = view! { <ConsolePage console=console job=job.get_value() output=name /> };
            (called, page.into_any())
        };
        let pages: Vec<_> = pages.get_value().into_iter().map(page).collect();
        (!pages.is_empty()).then(|| {
            view! {
                <h3>{t.at("problem_panel.outputs_header")}</h3>
                <Pairs items=pages columns=1 />
            }
        })
    };
    let screen = move || {
        if !opens {
            return view! { <p>{t.at("sso_credentials.console_absent")}</p> }.into_any();
        }
        let press = move |()| console.open(t, &job.read_value());
        view! {
            <p class="step-about">{t.at("sso_credentials.console_body")}</p>
            <div>
                <Button kind=Kind::Primary icon=svg::EXTERNAL off=off busy=busy press=press>
                    {t.at("sso_credentials.open_console_button")}
                </Button>
            </div>
            {named()}
        }
        .into_any()
    };
    let keys = move || {
        if !commands {
            return view! { <p>{t.at("sso_credentials.cli.absent")}</p> }.into_any();
        }
        view! {
            <Commands job=job.get_value() sample=in_page />
        }
        .into_any()
    };
    let ways = move || match closed.get() {
        Some(why) => view! { <Notice>{t.text(why)}</Notice> }.into_any(),
        None if !opens && !commands => {
            view! { <Notice>{t.at("sso_credentials.aws_access_unavailable")}</Notice> }.into_any()
        }
        None => view! {
            <div class="ways">
                <Step number=None title=t.at("sso_credentials.console_header")>
                    {screen()}
                </Step>
                <Step number=None title=t.at("sso_credentials.cli.section_header")>
                    {keys()}
                </Step>
            </div>
        }
        .into_any(),
    };
    view! {
        {move || view! { <Pairs items=items() columns=2 /> }}
        {ways}
    }
}

#[component]
fn Elsewhere(problem: Problem) -> impl IntoView {
    let t = use_t();
    let provider = provider_name(problem.provider()).to_owned();
    let page = sign_in_page(&problem);
    let named = StoredValue::new(provider);
    let fill = move |key: &'static str| t.fill(key, [("provider", named.get_value())]);
    let button = move || {
        page.map(|page| {
            view! {
                <div>
                    <External to=page button=Kind::Normal>
                        {move || fill("sso_credentials.external_portal_button")}
                    </External>
                </div>
            }
        })
    };
    let hint = if page.is_some() {
        "sso_credentials.external_portal_hint"
    } else {
        "sso_credentials.non_aws_body"
    };
    view! {
        <Step number=None title=Signal::derive(move || named.get_value())>
            <p class="said">{move || fill(hint)}</p>
            {button}
        </Step>
    }
}

/// Keys for the commands of AWS, which last for a short time and are kept nowhere.
#[component]
fn Commands(
    job: String,
    /// The keys lead nowhere outside of this page.
    sample: bool,
) -> impl IntoView {
    #[derive(Deserialize)]
    struct Issued {
        credentials: Credentials,
    }
    let t = use_t();
    let portal = use_portal();
    let issued = RwSignal::new(None::<(Credentials, String)>);
    // They look like the ones before them.
    let renewed = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let job = StoredValue::new(job);
    let issue = move |()| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let call = Call::get("portal/me/cli-credentials").query("jobId", &job.get_value());
            let answer = portal.check(portal.api().send::<Issued>(call).await);
            let ready = answer.map_err(|failure| explain(t, &failure));
            // Nothing is shown before it is known to lead only where it should.
            let ready = ready.and_then(|Issued { credentials }| {
                let script = credentials.script()?;
                Ok((credentials, script))
            });
            match ready {
                Ok(ready) => {
                    let _ = renewed.try_set(issued.try_get_untracked().flatten().is_some());
                    let _ = issued.try_set(Some(ready));
                }
                Err(why) => drop(error.try_set(Some(why))),
            }
            let _ = busy.try_set(false);
        });
    };
    let trouble = move || {
        error.get().map(|why| {
            view! {
                <Notice
                    tone=Tone::Bad
                    title=t.text("sso_credentials.cli.error_header")
                    close=Callback::new(move |()| error.set(None))
                >
                    {why}
                </Notice>
            }
        })
    };
    let shown = move || match issued.get() {
        Some((credentials, script)) => view! {
            <Issued
                credentials=credentials
                script=script
                busy=busy
                again=issue
                clear=move |()| {
                    renewed.set(false);
                    issued.set(None);
                }
            />
        }
        .into_any(),
        None => view! {
            <div>
                <Button icon=svg::KEY busy=busy press=issue>
                    {t.at("sso_credentials.cli.issue_button")}
                </Button>
            </div>
        }
        .into_any(),
    };
    view! {
        <p class="step-about">{t.at("sso_credentials.cli.body")}</p>
        // Nobody should type all of it first and learn this afterwards.
        {sample.then(|| view! { <p class="small">{t.at("sso_credentials.cli.in_page")}</p> })}
        {trouble}
        {move || {
            renewed
                .get()
                .then(|| view! { <Status tone=Tone::Good>{t.text("sso_credentials.cli.reissued")}</Status> })
        }}
        {shown}
    }
}

fn masked(secret: &str) -> String {
    let characters: Vec<char> = secret.chars().collect();
    let hidden = characters.len().saturating_sub(8);
    if hidden == 0 {
        return "•".repeat(characters.len());
    }
    let (first, last) = (&characters[..4], &characters[characters.len() - 4..]);
    let ends = |part: &[char]| part.iter().collect::<String>();
    format!(
        "{}{}{}",
        ends(first),
        "•".repeat(hidden.min(16)),
        ends(last)
    )
}

#[component]
fn Issued(
    credentials: Credentials,
    script: String,
    busy: RwSignal<bool>,
    #[prop(into)] again: Callback<()>,
    #[prop(into)] clear: Callback<()>,
) -> impl IntoView {
    let t = use_t();
    let revealed = RwSignal::new(false);
    let now = clock(1000);
    let ends = parse_date(&credentials.expiration).unwrap_or(0);
    let left = Memo::new(move |_| (ends - now.get()).max(0) / 1000);
    let expired = Memo::new(move |_| left.get() == 0);
    let state = move || {
        // Only `left`: something that depends on both would not hear of every second.
        let left = left.get();
        if left == 0 {
            view! {
                <Status tone=Tone::Bad>{t.text("sso_credentials.cli.expired_note")}</Status>
            }
            .into_any()
        } else {
            let left = [
                ("minutes", (left / 60).to_string()),
                ("seconds", format!("{:02}", left % 60)),
            ];
            let text = t.fill("sso_credentials.cli.ttl_remaining", left);
            view! { <p class="small">{text}</p> }.into_any()
        }
    };
    let value = move |(name, value, secret): (&'static str, String, bool)| {
        let text = value.clone();
        let seen = Signal::derive(move || {
            if secret && !revealed.get() {
                masked(&value)
            } else {
                value.clone()
            }
        });
        view! {
            <div>
                <dt>{name}</dt>
                <dd><Snippet text=text seen=seen /></dd>
            </div>
        }
    };
    let endpoint = credentials.endpoint();
    let in_simulator = endpoint.is_some();
    let values = [
        ("AWS_ACCESS_KEY_ID", Some(credentials.access_key_id), false),
        (
            "AWS_SECRET_ACCESS_KEY",
            Some(credentials.secret_access_key),
            true,
        ),
        ("AWS_SESSION_TOKEN", Some(credentials.session_token), true),
        ("AWS_REGION", Some(credentials.region), false),
        ("AWS_ENDPOINT_URL", endpoint, false),
    ];
    let values = values.into_iter();
    let values = values.filter_map(|(name, text, secret)| Some((name, text?, secret)));
    let steps = move || {
        (!expired.get()).then(|| {
            view! {
                <h3>{t.at("sso_credentials.cli.steps_header")}</h3>
                <ol>
                    <li>{t.at("sso_credentials.cli.step_open")}</li>
                    <li>{t.at("sso_credentials.cli.step_paste")}</li>
                    <li>
                        {t.at("sso_credentials.cli.step_verify")}
                        <Snippet text="aws sts get-caller-identity".to_owned() />
                    </li>
                    <li>{t.at("sso_credentials.cli.step_problem")}</li>
                </ol>
                {in_simulator
                    .then(|| view! { <p class="small">{t.at("sso_credentials.cli.simulator_note")}</p> })}
            }
        })
    };
    let secrets = move || {
        t.text(if revealed.get() {
            "sso_credentials.cli.hide_secrets_button"
        } else {
            "sso_credentials.cli.reveal_secrets_button"
        })
    };
    // The button that issued them is gone, so the focus goes on to what comes next.
    let copies = NodeRef::<leptos::html::Div>::new();
    Effect::new(move || {
        if let Some(copies) = copies.get() {
            browser::focus(&copies, "button");
        }
    });
    // First what one copies, then how one uses it, and last what one does without them.
    view! {
        {state}
        <div class="row" node_ref=copies>
            <Show when=move || !expired.get()>
                <Copy text=script.clone() label=t.at("sso_credentials.cli.copy_export_button") />
            </Show>
            <Button press=move |()| revealed.update(|revealed| *revealed = !*revealed)>
                {secrets}
            </Button>
        </div>
        <div class="values">
            <dl>{values.map(value).collect_view()}</dl>
        </div>
        {steps}
        <div class="row">
            <Button busy=busy press=again>
                {t.at("sso_credentials.cli.reissue_button")}
            </Button>
            <Button press=clear>{t.at("sso_credentials.cli.clear_button")}</Button>
        </div>
        <p class="small">{t.at("sso_credentials.cli.security_note")}</p>
    }
}

/// Every way into an account at a cloud: of the problem somebody came from, or of all of them.
#[component]
pub fn AccessPage(job: Option<String>) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let console = expect_context::<Console>();
    let local = portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    let alone = job.is_some();
    let jobs = Memo::new(move |_| {
        portal.view.with(|view| {
            let problems = view.as_ref()?.problems.iter();
            let problems = problems.filter(|problem| problem.in_cloud());
            let wanted = |problem: &&Problem| job.as_ref().is_none_or(|job| problem.job_id == *job);
            let jobs = problems
                .filter(wanted)
                .map(|problem| problem.job_id.clone());
            Some(jobs.collect::<Vec<_>>())
        })
    });
    let problem = move |job: String| {
        // What is shown of it does not change while it is there, and issued keys stay.
        let problem = portal.problem(&job)?;
        let entry = portal.entry(&problem.problem_id);
        let title = problem.clone();
        let title = Signal::derive(move || name(&title, entry.as_ref(), t.locale()));
        // Whoever came from a problem has the way back to it at the top already.
        let link = (!alone).then(|| {
            let to = crate::problems::address(&job);
            view! { <Link to=to>{t.at("sso_credentials.open_problem")}</Link> }
        });
        let heading = view! { <div class="row of"><h2>{title}</h2> {link}</div> };
        let ways = if problem.provider() == "aws" {
            view! { <Aws problem=problem console=console /> }.into_any()
        } else {
            view! { <Elsewhere problem=problem /> }.into_any()
        };
        Some(view! { <section class="stack m" class:part=!alone>{heading} {ways}</section> })
    };
    let read_only = Memo::new(move |_| portal.read_only());
    let closed = Memo::new(move |_| portal.closed());
    let about = Signal::derive(move || match closed.get() {
        Some(_) => String::new(),
        None => t.text("sso_credentials.description"),
    });
    let content = move || {
        if read_only.get() {
            return view! { <ReadOnly /> }.into_any();
        }
        let state = move || match jobs.with(|jobs| jobs.as_ref().map(Vec::len)) {
            None if portal.error.with(Option::is_none) => {
                view! { <Loading text=t.at("app.loading") /> }.into_any()
            }
            Some(0) => {
                view! { <Empty title=t.text("sso_credentials.empty_problems") /> }.into_any()
            }
            _ => ().into_any(),
        };
        // While nobody gets in, there is nothing to choose from.
        if let Some(why) = closed.get() {
            return view! { <Notice>{t.text(why)}</Notice> }.into_any();
        }
        view! {
            {state}
            <For
                each=move || jobs.get().unwrap_or_default()
                key=String::clone
                children=problem
            />
        }
        .into_any()
    };
    view! {
        // A run of one's own has it beside its clock.
        {(alone && !local).then(|| view! { <div class="way-back"><Return /></div> })}
        <Title text=t.at("sso_credentials.title") about=about />
        {crate::state::trouble(portal, t)}
        {content}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::failure::refused;
    use crate::testing::{problem, screen};

    #[test]
    fn hides_most_of_a_secret() {
        assert_eq!(masked("short"), "•••••");
        assert_eq!(masked("abcdEFGHIJwxyz"), "abcd••••••wxyz");
        // One line on a phone, and no word on how long the secret is.
        let long = masked(&format!("abcd{}wxyz", "E".repeat(56)));
        assert_eq!(long, format!("abcd{}wxyz", "•".repeat(16)));
    }

    #[test]
    fn offers_each_problem_its_own_way() {
        let gcp = json!({ "provider": "gcp", "accessCapabilities": ["external-portal"] });
        let problems = [
            problem(
                "aws",
                json!({ "awsAccountId": "123456789012", "region": "us-east-1" }),
            ),
            problem("cloud", gcp),
            problem("battle", json!({ "coordination": true })),
        ];
        screen(json!({ "problems": problems }), |shown| {
            provide_context(Console::new(shown.portal));
            let html = view! { <AccessPage job=None /> }.to_html();
            assert!(html.contains("123456789012"), "{html}");
            assert!(html.contains("https://console.cloud.google.com/"), "{html}");
            assert!(!html.contains(">battle<"), "{html}");
            let issue = shown.t.text("sso_credentials.cli.issue_button");
            assert_eq!(html.matches(&issue).count(), 1);
            assert!(html.contains(&shown.t.text("sso_credentials.cli.section_header")));
            assert!(html.contains(&shown.t.text("sso_credentials.cli.body")));
            assert!(!html.contains("aria-expanded"));
            assert!(!html.contains(&shown.t.text("sso_credentials.cli.reveal_secrets_button")));
            assert!(!html.contains(&shown.t.text("sso_credentials.cli.reissue_button")));
            assert!(!html.contains("AWS_SECRET_ACCESS_KEY"));
        });
        let division = json!({
            "division": "ai", "actor": "human", "readOnly": true, "agentModel": "",
            "agentBudget": "",
        });
        screen(
            json!({ "problems": problems_of_one(), "division": division }),
            |shown| {
                provide_context(Console::new(shown.portal));
                let html = view! { <AccessPage job=None /> }.to_html();
                assert!(
                    html.contains(&shown.t.text("division.read_only_header")),
                    "{html}"
                );
                assert!(!html.contains("123456789012"), "{html}");
            },
        );
    }

    #[test]
    fn says_which_way_a_problem_does_not_have() {
        for (access, console, keys) in [
            (vec!["console", "cli-credentials"], true, true),
            (vec!["console"], true, false),
            (vec!["cli-credentials"], false, true),
        ] {
            let problems = [problem(
                "aws",
                json!({ "consoleKind": "simulator", "accessCapabilities": access }),
            )];
            screen(json!({ "problems": problems }), |shown| {
                provide_context(Console::new(shown.portal));
                let html = view! { <AccessPage job=None /> }.to_html();
                let has = |key: &str| html.contains(&shown.t.text(key));
                // Both ways have their place, whether this problem has them or not.
                assert!(has("sso_credentials.console_header"), "{html}");
                assert!(has("sso_credentials.cli.section_header"), "{html}");
                assert_eq!(has("sso_credentials.open_console_button"), console);
                assert_eq!(has("sso_credentials.console_absent"), !console);
                assert_eq!(has("sso_credentials.cli.issue_button"), keys);
                assert_eq!(has("sso_credentials.cli.absent"), !keys);
                assert!(!html.contains("AWS_ENDPOINT_URL"));
            });
        }
    }

    #[test]
    fn shows_only_the_problem_that_somebody_came_from() {
        let account = json!({ "awsAccountId": "123456789012" });
        let problems = [
            problem("one", account.clone()),
            problem("two", account),
            problem("box", json!({ "provider": "docker" })),
        ];
        screen(json!({ "problems": problems }), |shown| {
            provide_context(Console::new(shown.portal));
            let count = |job: Option<&str>| {
                let job = job.map(str::to_owned);
                let html = view! { <AccessPage job=job /> }.to_html();
                let open = shown.t.text("sso_credentials.open_console_button");
                assert!(!html.contains("docker"), "{html}");
                html.matches(&open).count()
            };
            assert_eq!(count(None), 2);
            assert_eq!(count(Some("job-two")), 1);
        });
        assert!(is_here("/tools/sso") && is_here(&address("a b")));
        assert!(!is_here("/tools/ssoo") && !is_here("/problems/a"));
    }

    #[test]
    fn pages_of_the_console_stand_with_the_other_ways_in() {
        let page = "https://us-east-1.console.aws.amazon.com/cloudshell/home";
        let problems = [problem(
            "aws",
            json!({
                "awsAccountId": "123456789012",
                "stackOutputs": { "CloudShellConsoleUrl": page, "Shop": "http://shop.example/" },
            }),
        )];
        screen(json!({ "problems": problems }), |shown| {
            provide_context(Console::new(shown.portal));
            let here = view! { <AccessPage job=None /> }.to_html();
            assert!(here.contains(">CloudShell<") && !here.contains("shop.example"));
            let job = "job-aws".to_owned();
            let there = view! { <crate::problem::ProblemPage job=job /> }.to_html();
            assert!(!there.contains("CloudShell") && there.contains("shop.example"));
            assert!(there.contains(&shown.t.text("problem_panel.open_access")));
            assert!(!there.contains(&shown.t.text("sso_credentials.open_console_button")));
        });
    }

    fn problems_of_one() -> [serde_json::Value; 1] {
        [problem("aws", json!({ "awsAccountId": "123456789012" }))]
    }

    #[test]
    fn says_what_failed() {
        screen(json!({}), |shown| {
            let t = shown.t;
            let body = json!({
                "error": "assume_role_failed", "stage": "competitor", "reason": "denied",
            });
            let text = explain(t, &refused(500, body));
            let stage = t.text("sso_credentials.cli.stage_competitor");
            assert!(text.contains(&stage) && text.contains("denied"), "{text}");
            let text = explain(t, &refused(409, json!({ "error": "not_ready" })));
            assert_eq!(text, t.text("sso_credentials.error_not_ready"));
        });
    }

    #[test]
    fn issued_keys_say_how_to_use_them_and_stay_masked() {
        for simulator in [true, false] {
            let credentials: Credentials = serde_json::from_value(json!({
                "simulator": simulator,
                "endpointUrl": simulator.then_some("http://127.0.0.1:4100"),
                "accessKeyId": "ASIAEXAMPLE",
                "secretAccessKey": "secret-of-the-key",
                "sessionToken": "token-of-the-session",
                "expiration": "2999-01-01T00:00:00.000Z",
                "region": "ap-northeast-1",
            }))
            .expect("credentials");
            screen(json!({ "problems": [] }), |shown| {
                let busy = RwSignal::new(false);
                let html = view! {
                    <Issued
                        credentials=credentials.clone()
                        script=String::new()
                        busy=busy
                        again=|()| ()
                        clear=|()| ()
                    />
                }
                .to_html();
                let at = |key: &str| html.find(&shown.t.text(key));
                let order = [
                    "sso_credentials.cli.copy_export_button",
                    "sso_credentials.cli.steps_header",
                    "sso_credentials.cli.reissue_button",
                    "sso_credentials.cli.security_note",
                ]
                .map(|key| at(key).unwrap_or_else(|| panic!("{key}: {html}")));
                assert!(order.is_sorted(), "{order:?}");
                assert_eq!(
                    at("sso_credentials.cli.simulator_note").is_some(),
                    simulator
                );
                assert!(html.contains("ASIAEXAMPLE"), "{html}");
                assert!(!html.contains("secret-of-the-key"), "{html}");
                assert!(!html.contains("token-of-the-session"), "{html}");
            });
        }
    }
}
