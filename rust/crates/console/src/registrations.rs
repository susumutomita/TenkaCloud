//! Manage local registrations without changing the Play list or the current event.
use crate::catalog::use_offers;
use crate::source::Source;
use crate::state::use_console;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Copy, Field, Line, Notice, Segments, Tone};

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

type Pending = RwSignal<Option<Change>>;

fn send(
    offers: crate::catalog::Offers,
    source: Source<Listing>,
    pending: Pending,
    change: Change,
    decision: Option<bool>,
) {
    pending.set(None);
    source.attempt(async move {
        let mut body = change.body.clone();
        if let Some(allow) = decision {
            body["allowCode"] = allow.into();
        }
        match source
            .console
            .tell(Call::post(change.url.clone()).json(body))
            .await
        {
            Err(e) if e.status() == 409 && e.reason() == Some("code_not_allowed") => {
                pending.try_set(Some(change));
                Ok(())
            }
            Err(e) => Err(e),
            Ok(()) => {
                offers.load();
                Ok(())
            }
        }
    })
}

#[component]
fn Repair(error: String) -> impl IntoView {
    let t = use_t();
    let prompt = format!("{}\n\n{}", t.text("problems.repair_prompt"), error);
    view! {<Notice tone=Tone::Bad><div style="overflow-wrap:anywhere;white-space:pre-wrap">{error}</div>
    <Copy text=prompt label=t.at("problems.repair")/></Notice>}
}

#[component]
fn Row(entry: Entry, source: Source<Listing>, pending: Pending) -> impl IntoView {
    let t = use_t();
    let offers = use_offers();
    let standard = entry.kind == "standard";
    let name = if standard {
        t.text("existing.standard")
    } else {
        entry.location.clone()
    };
    let url = path(["host", "catalog", "sources", &entry.id]);
    let reload = Change {
        url: format!("{url}/reload"),
        body: json!({}),
        location: entry.location,
    };
    let remove = move |()| {
        let call = Call::delete(url.clone());
        source.attempt(async move {
            source.console.tell(call).await?;
            offers.load();
            Ok(())
        })
    };
    view! {<div class="stack s" style="overflow-wrap:anywhere">
        <strong>{name}</strong>
        {entry.revision.filter(|_|entry.kind=="git").map(|revision|view!{<code>{revision}</code>})}
        <div>{entry.problem_ids.join(", ")}</div>
        {entry.error.map(|error|view!{<Repair error=error/>})}
        {(!standard).then(||view!{<div class="row">
            <Button press=move|()|send(offers,source,pending,reload.clone(),None)>{t.at("existing.reload")}</Button>
            <Button press=remove>{t.at("existing.remove")}</Button>
        </div>})}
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
    let pending = Pending::new(None);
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
            pending,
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
        }) || pending.with(Option::is_some)
    };
    view! {<section class="stack">
        <h2>{t.at("existing.heading")}</h2>
        <fieldset class="card stack make-challenge" style="min-width:0" disabled=off>
            {move||view!{<Segments label=t.at("existing.heading") choices=vec![(false,t.text("existing.folder")),(true,t.text("existing.git"))] chosen=git choose=move |v|git.set(v)/>}}
            {move||if git.get(){view!{
                <Field label=t.at("existing.url")><Line text=repo kind="url" example="https://example.org/pack.git".to_owned()/></Field>
                <Field label=t.at("existing.commit")><Line text=revision/></Field>
            }.into_any()}else{view!{
                <Field label=t.at("existing.path")><Line text=folder example="/Users/me/my-problems".to_owned()/></Field>
            }.into_any()}}
            <div class="row"><Button press=add off=move||location().is_empty()||(git.get()&&revision.with(|r|r.trim().is_empty()))>{t.at("existing.add")}</Button></div>
            {source.is_none().then(||view!{<p>{t.at("existing.preview")}</p>})}
        </fieldset>
        {source.map(|source|view!{
            {move||pending.get().map(|change|{
                let disabled=change.clone();
                view!{<Notice tone=Tone::Warning>
                    <strong style="overflow-wrap:anywhere">{change.location.clone()}</strong>
                    <p>{t.at("existing.trust")}</p>
                    <div class="row">
                        <Button press=move|()|pending.set(None)>{t.at("existing.cancel")}</Button>
                        <Button press=move|()|send(offers,source,pending,disabled.clone(),Some(false))>{t.at("existing.disable")}</Button>
                        <Button press=move|()|send(offers,source,pending,change.clone(),Some(true))>{t.at("existing.allow")}</Button>
                    </div>
                </Notice>}
            })}
            {move||source.error().map(|error|view!{<Repair error=error/>})}
            <fieldset class="card stack make-challenge" style="min-width:0" disabled=off>
                {move||source.value.with(|value|value.iter().flat_map(|v|v.sources.iter().rev().cloned()).map(|entry|view!{<Row entry=entry source=source pending=pending/>}).collect_view())}
            </fieldset>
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
