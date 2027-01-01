//! Manage local registrations without changing the Play list or the current event, and say where
//! those of a shared service came from.
use crate::catalog::use_offers;
use crate::source::Source;
use crate::state::use_console;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Copy, Field, Line, Loading, Notice, Segments, Snippet, Tone};
use tenkacloud_ui::router::Link;

const ROOT: &str = "host/catalog/sources";

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Listing {
    can_add: bool,
    sources: Vec<Entry>,
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    kind: String,
    location: String,
    revision: Option<String>,
    problem_ids: Vec<String>,
    error: Option<String>,
}

#[derive(Clone)]
struct Change {
    url: String,
    location: String,
    body: Value,
}

/// What became of the last press on this page, unless the files need a repair.
#[derive(Clone)]
enum Answer {
    /// The source holds code. Nothing was changed yet.
    Trust(Change),
    NoFolder(String),
    Added(String),
}

type Answers = RwSignal<Option<Answer>>;

fn send(
    offers: crate::catalog::Offers,
    source: Source<Listing>,
    answers: Answers,
    change: Change,
    decision: Option<bool>,
) {
    answers.set(None);
    source.attempt_or(async move {
        let mut body = change.body.clone();
        if let Some(allow) = decision {
            body["allowCode"] = allow.into();
        }
        let sent = Call::post(change.url.clone()).json(body);
        let answer = match source.console.tell(sent).await {
            Ok(()) => {
                offers.load();
                Answer::Added(change.location)
            }
            Err(e) => match e.reason() {
                Some("code_not_allowed") => Answer::Trust(change),
                Some("no_folder") => Answer::NoFolder(change.location),
                _ => {
                    let said = e.detail("message").and_then(Value::as_str);
                    return Err(said.map_or_else(|| e.to_string(), str::to_owned));
                }
            },
        };
        answers.try_set(Some(answer));
        Ok(())
    })
}

/// What was added on this computer, the newest first. Nobody can change the standard challenges.
fn own(source: Source<Listing>) -> Option<Vec<Entry>> {
    source.value.with(|listing| {
        let all = listing.iter().flat_map(|listing| &listing.sources).rev();
        let rows: Vec<Entry> = all.filter(|e| e.kind != "standard").cloned().collect();
        (!rows.is_empty()).then_some(rows)
    })
}

#[component]
fn Repair(error: String) -> impl IntoView {
    let t = use_t();
    let prompt = format!("{}\n\n{}", t.text("problems.repair_prompt"), error);
    view! {<Notice tone=Tone::Bad><p>{t.at("existing.failed")}</p><div style="overflow-wrap:anywhere;white-space:pre-wrap">{error}</div>
    <Copy text=prompt label=t.at("problems.repair")/></Notice>}
}

#[component]
fn Row(entry: Entry, source: Source<Listing>, answers: Answers) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let name = entry.location.clone();
    let problems = StoredValue::new(entry.problem_ids);
    let links = move || {
        problems.with_value(|ids| {
            let link = |id: &String| {
                let name = offers.name(t, id);
                view! {<Link to=format!("/problems/{id}")>{name}</Link>}
            };
            ids.iter().map(link).collect_view()
        })
    };
    let url = path(["host", "catalog", "sources", &entry.id]);
    let reload = Change {
        url: format!("{url}/reload"),
        body: json!({}),
        location: entry.location,
    };
    let remove = move |()| {
        let call = Call::delete(url.clone());
        answers.set(None);
        source.attempt(async move {
            source.console.tell(call).await?;
            offers.load();
            Ok(())
        })
    };
    view! {<div class="stack s" style="overflow-wrap:anywhere">
        <strong>{name}</strong>
        {entry.revision.filter(|_|entry.kind=="git").map(|revision|view!{<code>{revision}</code>})}
        <div class="row">{links}</div>
        {entry.error.map(|error|view!{<Repair error=error/>})}
        <div class="row">
            <Button press=move|()|send(offers,source,answers,reload.clone(),None)>{t.at("existing.reload")}</Button>
            <Button press=remove>{t.at("existing.remove")}</Button>
        </div>
    </div>}
}

#[component]
fn Form(#[prop(optional)] source: Option<Source<Listing>>) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let git = RwSignal::new(false);
    let folder = RwSignal::new(String::new());
    let repo = RwSignal::new(String::new());
    let revision = RwSignal::new(String::new());
    let answers = Answers::new(None);
    let location = move || {
        if git.get() { repo.get() } else { folder.get() }
            .trim()
            .to_owned()
    };
    let add = move |()| {
        let Some(source) = source else { return };
        let location = location();
        let body = if git.get_untracked() {
            json!({"url":location,"ref":revision.get_untracked().trim()})
        } else {
            json!({"path":location})
        };
        send(
            offers,
            source,
            answers,
            Change {
                url: ROOT.into(),
                location,
                body,
            },
            None,
        )
    };
    let off = move || {
        source.is_none_or(|s| {
            s.busy.get() || !s.value.with(|v| v.as_ref().is_some_and(|l| l.can_add))
        }) || answers.with(|answer| matches!(answer, Some(Answer::Trust(_))))
    };
    Effect::new(move |_| {
        let Some(Answer::Added(added)) = answers.get() else {
            return;
        };
        if untrack(location) == added {
            for typed in [folder, repo, revision] {
                typed.set(String::new());
            }
        }
    });
    let said = move |source| {
        Some(match answers.get()? {
            Answer::Trust(change) => {
                let disabled = change.clone();
                view!{<Notice tone=Tone::Warning>
                    <strong style="overflow-wrap:anywhere">{change.location.clone()}</strong>
                    <p>{t.at("existing.trust")}</p>
                    <div class="row">
                        <Button press=move|()|answers.set(None)>{t.at("existing.cancel")}</Button>
                        <Button press=move|()|send(offers,source,answers,disabled.clone(),Some(false))>{t.at("existing.disable")}</Button>
                        <Button press=move|()|send(offers,source,answers,change.clone(),Some(true))>{t.at("existing.allow")}</Button>
                    </div>
                </Notice>}
            }
            .into_any(),
            Answer::NoFolder(path) => view! {
                <Notice tone=Tone::Bad>
                    <div style="overflow-wrap:anywhere">{t.fill("existing.missing", [("path", path)])}</div>
                </Notice>
            }
            .into_any(),
            Answer::Added(_) => {
                view! { <Notice tone=Tone::Good>{t.at("existing.added")}</Notice> }.into_any()
            }
        })
    };
    view! {<section class="stack">
        <h2>{t.at("existing.heading")}</h2>
        <p>{t.at("existing.about")}</p>
        <fieldset class="card stack make-challenge" style="min-width:0" disabled=off>
            {move||view!{<Segments label=t.at("existing.type") choices=vec![(false,t.text("existing.folder")),(true,t.text("existing.git"))] chosen=git choose=move |v|git.set(v)/>}}
            {move||if git.get(){view!{
                <Field label=t.at("existing.url")><Line text=repo kind="url" example="https://example.org/pack.git".to_owned()/></Field>
                <Field label=t.at("existing.commit")><Line text=revision/></Field>
            }.into_any()}else{view!{
                <Field label=t.at("existing.path") note=t.at("existing.path_note")><Line text=folder example="~/Downloads/my-problems".to_owned()/></Field>
            }.into_any()}}
            <div class="row"><Button press=add off=move||location().is_empty()||(git.get()&&revision.with(|r|r.trim().is_empty()))>{t.at("existing.add")}</Button></div>
            {source.is_none().then(||view!{<p>{t.at("existing.preview")}</p>})}
        </fieldset>
        {source.map(|source|view!{
            {move||said(source)}
            {move||source.busy.get().then(||view!{<Loading/>})}
            {move||source.error().map(|error|view!{<Repair error=error/>})}
            {move||own(source).map(|rows|view!{
                <fieldset class="card stack make-challenge" style="min-width:0" disabled=off>
                    {rows.into_iter().map(|entry|view!{<Row entry=entry source=source answers=answers/>}).collect_view()}
                    <p class="small muted">{t.at("existing.kept")}</p>
                </fieldset>
            })}
        })}
    </section>}
}

#[component]
pub fn Existing(preview: bool) -> impl IntoView {
    let offers = use_offers();
    let console = use_console();
    let enabled = Memo::new(move |_| {
        console.is_owner()
            && offers
                .catalog
                .with(|v| v.as_ref().is_some_and(|c| c.can_add))
    });
    move || {
        if preview {
            Some(view! {<Form/>}.into_any())
        } else if enabled.get() {
            let source = Source::<Listing>::new(console, None, || Call::get(ROOT));
            Some(view! {<Form source=source/>}.into_any())
        } else {
            None
        }
    }
}

/// What the latest deployment brought into a shared service, and how to bring more.
#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Deployed {
    deployed_at: Option<String>,
    sources: Vec<Origin>,
    add: Option<String>,
    deploy: Option<String>,
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Origin {
    kind: String,
    location: String,
    problem_ids: Vec<String>,
}

/// A command as the service writes it, with what the reader fills in named in their language.
fn command(t: T, text: &str) -> String {
    let blanks = [
        ("<folder>", "deployed.folder"),
        ("<your catalog>", "deployed.catalog"),
        ("<the other options of the last time>", "deployed.options"),
    ];
    let filled = |text: String, (blank, key): (&str, &str)| {
        text.replace(blank, &format!("<{}>", t.text(key)))
    };
    blanks.into_iter().fold(text.to_owned(), filled)
}

#[component]
fn Steps(deployed: Deployed) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let Deployed {
        deployed_at,
        sources,
        add,
        deploy,
    } = deployed;
    let own = sources.into_iter().filter(|it| it.kind != "standard");
    let row = move |origin: Origin| {
        let link = |id: String| {
            let name = offers.name(t, &id);
            view! {<Link to=format!("/problems/{id}")>{name}</Link>}
        };
        let links = match origin.problem_ids.is_empty() {
            true => t.at("deployed.cannot").into_any(),
            false => {
                let links = origin.problem_ids.into_iter().map(link);
                links.collect_view().into_any()
            }
        };
        view! {<div class="stack xs" style="overflow-wrap:anywhere">
            <strong>{origin.location}</strong>
            <div class="row">{links}</div>
        </div>}
    };
    let own: Vec<_> = own.map(row).collect();
    let since = deployed_at.map(|at| {
        let at = tenkacloud_ui::time::local(&at);
        let key = match deploy.is_some() {
            true => "deployed.at",
            false => "deployed.since",
        };
        t.fill(key, [("at", at)])
    });
    let here = match own.is_empty() {
        true => view! {<p>{t.at("deployed.none")}</p>}.into_any(),
        false => own.into_any(),
    };
    let snippet =
        move |text: Option<String>| text.map(|it| view! {<Snippet text=command(t, &it)/>});
    let remove = add.is_some().then(|| {
        view! {<span class="small muted">{t.at("deployed.remove")}</span>}
    });
    let bring = match add.is_some() {
        true => "deployed.add",
        false => "deployed.extend",
    };
    let publish = match deploy.is_some() {
        true => "deployed.deploy",
        false => "deployed.restart",
    };
    view! {
        <div class="stack s">
            <h2>{t.at("deployed.how")}</h2>
            <p>{t.at("deployed.who")}</p>
        </div>
        <ol class="steps">
            <li><div>{t.at("deployed.make")}</div></li>
            <li><div class="stack xs"><span>{t.at(bring)}</span>{snippet(add)}{remove}</div></li>
            <li><div class="stack xs"><span>{t.at(publish)}</span>{snippet(deploy)}
                <span class="small muted">{t.at("deployed.running")}</span></div></li>
            <li><div class="stack xs"><span>{t.at("deployed.choose")}</span>
                <span><Link to="/events">{t.at("nav.events")}</Link></span></div></li>
        </ol>
        <div class="stack s">
            <h2>{t.at("deployed.heading")}</h2>
            {here}
            {since.map(|since| view! {<p class="small muted">{since}</p>})}
        </div>
    }
}

/// On the list of a shared service, nobody can add a challenge. This says who can, and how.
#[component]
pub fn FromDeployment() -> impl IntoView {
    let source = Source::<Deployed>::new(use_console(), None, || Call::get(ROOT));
    view! {
        <div class="card stack">
            {move || source.error().map(|error| view! {<Notice tone=Tone::Bad>{error}</Notice>})}
            {move || match source.value.get() {
                Some(deployed) => view! {<Steps deployed=deployed/>}.into_any(),
                None if source.error().is_none() => view! {<Loading/>}.into_any(),
                None => ().into_any(),
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem, screen};

    #[test]
    fn a_shared_service_says_what_was_deployed_and_how_to_deploy_more() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            offers
                .catalog
                .set(Some(catalog(vec![problem("mine", json!({}))])));
            let html = |answer: Value| {
                let deployed = serde_json::from_value(answer).expect("an answer");
                view! { <Steps deployed=deployed /> }.to_html()
            };
            let standard = json!({
                "kind": "standard", "location": "TenkaCloudChallenge", "problemIds": ["usual"],
            });
            let mine = json!({
                "kind": "folder", "location": "my-problems", "problemIds": ["mine"],
            });
            let unusable = json!({
                "kind": "folder", "location": "only-docker", "problemIds": [],
            });
            let deployed = html(json!({
                "canAdd": false, "deployedAt": "2027-01-01T12:00:00.000Z",
                "sources": [standard, mine, unusable],
                "add": "tenkacloud pack add <folder>", "deploy": "tenkacloud deploy aws",
            }));
            assert!(deployed.contains("/problems/mine") && deployed.contains("my-problems"));
            assert!(!deployed.contains("usual"), "{deployed}");
            assert!(
                deployed.contains("only-docker") && deployed.contains("選べる問題はありません")
            );
            assert!(deployed.contains("tenkacloud pack add &lt;問題のフォルダー&gt;"));
            assert!(deployed.contains("tenkacloud deploy aws"));
            assert!(deployed.contains("デプロイした日時"));
            let started = html(json!({
                "canAdd": false, "deployedAt": null, "sources": [standard],
                "add": null, "deploy": null,
            }));
            assert!(started.contains("標準の問題だけ") && started.contains("起動し直します"));
            assert!(!started.contains("class=\"snippet\""), "{started}");
        });
    }

    #[test]
    fn only_added_sources_are_listed_and_each_challenge_leads_to_its_page() {
        screen(|shown| {
            let offers = Offers::provide(shown.console);
            offers
                .catalog
                .set(Some(catalog(vec![problem("mine", json!({}))])));
            let source = Source::<Listing>::new(shown.console, None, || Call::get(ROOT));
            let list = |sources: Value| {
                let listing = json!({ "canAdd": true, "sources": sources });
                source
                    .value
                    .set(Some(serde_json::from_value(listing).expect("a listing")));
                view! { <Form source=source /> }.to_html()
            };
            let standard = json!({
                "id": "standard-0", "kind": "standard", "location": "bundled",
                "problemIds": ["hello-world"],
            });
            let before = list(json!([standard]));
            assert_eq!(before.matches("<fieldset").count(), 1, "{before}");
            assert!(!before.contains("hello-world"));
            let mine = json!({
                "id": "a", "kind": "folder", "location": "/my", "problemIds": ["mine"],
            });
            let after = list(json!([standard, mine]));
            assert!(after.contains("/problems/mine"), "{after}");
            assert!(after.contains("Problem mine") && after.contains("/my"));
            assert!(!after.contains("hello-world"));
            let kept = "ファイルは消えません";
            assert!(after.contains(kept) && !before.contains(kept));
        });
    }
}
