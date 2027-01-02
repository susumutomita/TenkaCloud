//! Access to the AWS account of a problem, or the way to another cloud.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::browser::{Tab, clock, open_apart};
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Copy, Empty, External, Kind, Loading, Notice, Pairs, Panel, Status, Title, Tone,
};

use crate::cli::Credentials;
use crate::division::ReadOnly;
use crate::model::Problem;
use crate::state::{Portal, use_portal};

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

fn console_text(problem: &Problem) -> &'static str {
    if problem.in_simulator() {
        "sso_credentials.open_simulator_console_button"
    } else {
        "sso_credentials.open_console_button"
    }
}

#[component]
fn Aws(problem: Problem, console: Console) -> impl IntoView {
    let t = use_t();
    let (opens, commands) = (problem.allows("console"), problem.allows("cli-credentials"));
    let job = StoredValue::new(problem.job_id.clone());
    let opening = move || console.opening.get();
    let busy = Signal::derive(move || opening() == Some((job.get_value(), None)));
    let off = Signal::derive(move || opening().is_some() && !busy.get());
    let text = console_text(&problem);
    let portal = use_portal();
    let closed = Memo::new(move |_| portal.closed());
    let button = move || {
        (opens && closed.get().is_none()).then(|| {
            let press = move |()| console.open(t, &job.read_value());
            view! {
                <Button kind=Kind::Primary icon=svg::EXTERNAL off=off busy=busy press=press>
                    {t.at(text)}
                </Button>
            }
        })
    };
    let account = problem.aws_account_id.clone().unwrap_or_default();
    let region = problem.region.clone().unwrap_or_default();
    let items = move || {
        vec![
            (
                t.text("sso_credentials.label_aws_account"),
                view! { <code>{account.clone()}</code> }.into_any(),
            ),
            (
                t.text("sso_credentials.label_region"),
                region.clone().into_any(),
            ),
        ]
    };
    view! {
        <Panel code=true title=problem.problem_id.clone() actions=button>
            <div class="stack m">
            {(!opens && commands && !problem.terminal && problem.in_simulator())
                .then(|| view! { <Notice>{t.at("sso_credentials.simulator_console_absent")}</Notice> })}
            {(!opens && !commands)
                .then(|| view! { <p>{t.at("sso_credentials.aws_access_unavailable")}</p> })}
            {move || view! { <Pairs items=items() columns=2 /> }}
            {move || match closed.get() {
                Some(why) => view! { <p>{t.text(why)}</p> }.into_any(),
                None => commands.then(|| view! { <Commands job=job.get_value() /> }).into_any(),
            }}
            </div>
        </Panel>
    }
}

#[component]
fn Elsewhere(problem: Problem) -> impl IntoView {
    let t = use_t();
    let provider = provider_name(problem.provider()).to_owned();
    let page = sign_in_page(&problem);
    let named = StoredValue::new(provider.clone());
    let fill = move |key: &'static str| t.fill(key, [("provider", named.get_value())]);
    let button = move || {
        page.map(|page| {
            view! {
                <External to=page button=Kind::Normal>
                    {move || fill("sso_credentials.external_portal_button")}
                </External>
            }
        })
    };
    let hint = if page.is_some() {
        "sso_credentials.external_portal_hint"
    } else {
        "sso_credentials.non_aws_body"
    };
    view! {
        <Panel code=true title=problem.problem_id.clone() actions=button>
            {move || {
                let items = vec![
                    (t.text("sso_credentials.label_provider"), named.get_value().into_any()),
                ];
                view! { <Pairs items=items columns=2 /> }
            }}
            <p class="said">{move || fill(hint)}</p>
        </Panel>
    }
}

/// Keys for the commands of AWS, which last for a short time and are kept nowhere.
#[component]
fn Commands(job: String) -> impl IntoView {
    #[derive(Deserialize)]
    struct Issued {
        credentials: Credentials,
    }
    let t = use_t();
    let portal = use_portal();
    let issued = RwSignal::new(None::<(Credentials, String)>);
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
                Ok(ready) => drop(issued.try_set(Some(ready))),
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
                clear=move |()| issued.set(None)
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
        <Panel minor=true title=t.at("sso_credentials.cli.section_header")>
            <div class="stack s">
                <p class="small">{t.at("sso_credentials.cli.body")}</p>
                {trouble}
                {shown}
            </div>
        </Panel>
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
    format!("{}{}{}", ends(first), "•".repeat(hidden), ends(last))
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
        if expired.get() {
            view! {
                <Status tone=Tone::Bad>{t.text("sso_credentials.cli.expired_note")}</Status>
            }
            .into_any()
        } else {
            let left = format!("{}m {:02}s", left.get() / 60, left.get() % 60);
            let text = t.fill("sso_credentials.cli.ttl_remaining", [("remaining", left)]);
            view! { <p class="small info">{text}</p> }.into_any()
        }
    };
    let value = move |(name, value, secret): (&'static str, String, bool)| {
        let text = value.clone();
        let shown = move || {
            if secret && !revealed.get() {
                masked(&value)
            } else {
                value.clone()
            }
        };
        view! {
            <div>
                <strong>{name}</strong>
                <p class="row">
                    <code class="secret">{shown}</code>
                    <Copy text=text kind=Kind::Icon />
                </p>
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
        (in_simulator && !expired.get()).then(|| {
            let step = move |name: &'static str| t.text(&format!("sso_credentials.cli.simulator_{name}"));
            view! {
                <Notice title=step("steps_header")>
                    <ol>
                        <li>{step("step_install")}</li>
                        <li>{step("step_export")}</li>
                        <li>{step("step_verify")} " " <code>"aws sts get-caller-identity"</code></li>
                        <li>{step("step_problem")}</li>
                    </ol>
                    <p class="small">{step("s3_note")}</p>
                    <p class="small">{step("endpoint_note")}</p>
                    <p class="small">{step("shell_note")}</p>
                </Notice>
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
    view! {
        {state}
        {values.map(value).collect_view()}
        {steps}
        <div class="row">
            <Show when=move || !expired.get()>
                <Copy text=script.clone() label=t.at("sso_credentials.cli.copy_export_button") />
            </Show>
            <Button press=move |()| revealed.update(|revealed| *revealed = !*revealed)>
                {secrets}
            </Button>
            <Button busy=busy press=again>
                {t.at("sso_credentials.cli.reissue_button")}
            </Button>
            <Button kind=Kind::Plain press=clear>
                {t.at("sso_credentials.cli.clear_button")}
            </Button>
        </div>
        <p class="small">{t.at("sso_credentials.cli.security_note")}</p>
    }
}

#[component]
pub fn AccessPage() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let console = expect_context::<Console>();
    let problems = Memo::new(move |_| {
        portal.view.with(|view| {
            let problems = view.as_ref()?.problems.iter();
            let elsewhere = problems.filter(|problem| problem.provider() != "native");
            Some(elsewhere.cloned().collect::<Vec<_>>())
        })
    });
    let jobs = move || {
        let problems = problems.get().unwrap_or_default().into_iter();
        problems.map(|problem| problem.job_id).collect::<Vec<_>>()
    };
    let problem = move |job: String| {
        // What is shown of it does not change while it is there, and issued keys stay.
        let problem = portal.problem(&job)?;
        Some(if problem.provider() == "aws" {
            view! { <Aws problem=problem console=console /> }.into_any()
        } else {
            view! { <Elsewhere problem=problem /> }.into_any()
        })
    };
    let read_only = Memo::new(move |_| portal.read_only());
    let content = move || {
        if read_only.get() {
            return view! { <ReadOnly /> }.into_any();
        }
        let state = move || match problems.with(|problems| problems.as_ref().map(Vec::len)) {
            None if portal.error.with(Option::is_none) => {
                view! { <Loading text=t.at("app.loading") /> }.into_any()
            }
            Some(0) => {
                view! { <Empty title=t.text("sso_credentials.empty_problems") /> }.into_any()
            }
            _ => ().into_any(),
        };
        view! {
            <Notice title=t.at("sso_credentials.howto_header")>
                <p class="said">{t.at("sso_credentials.howto_body")}</p>
                {move || problems.with(|items| items.as_ref().is_some_and(|items| items.iter().any(|p| p.allows("cli-credentials"))))
                    .then(|| view! { <p class="said">{t.at("sso_credentials.howto_cli")}</p> })}
            </Notice>
            {state}
            <For each=jobs key=String::clone children=problem />
        }
        .into_any()
    };
    view! {
        <Title text=t.at("sso_credentials.title") about=t.at("sso_credentials.description") />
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
            let html = view! { <AccessPage /> }.to_html();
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
                let html = view! { <AccessPage /> }.to_html();
                assert!(
                    html.contains(&shown.t.text("division.read_only_header")),
                    "{html}"
                );
                assert!(!html.contains("123456789012"), "{html}");
            },
        );
    }

    #[test]
    fn console_only_problems_do_not_suggest_cli() {
        let problems = [problem(
            "aws",
            json!({
                "consoleKind": "simulator", "accessCapabilities": ["console"]
            }),
        )];
        screen(json!({"problems": problems}), |shown| {
            provide_context(Console::new(shown.portal));
            let html = view! { <AccessPage /> }.to_html();
            assert!(
                html.contains(
                    &shown
                        .t
                        .text("sso_credentials.open_simulator_console_button")
                )
            );
            assert!(!html.contains(&shown.t.text("sso_credentials.cli.issue_button")));
            assert!(!html.contains(&shown.t.text("sso_credentials.howto_cli")));
            assert!(!html.contains("AWS_ENDPOINT_URL"));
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
}
