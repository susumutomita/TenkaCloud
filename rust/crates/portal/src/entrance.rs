//! A person keeps a sealed session across devices and team changes.
use crate::state::{Portal, use_portal};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use tenkacloud_ui::{
    browser::{self, Kept},
    entrance::{address, short},
    http::{Api, Call},
    i18n::use_t,
    parts::{Button, Kind, Loading, Panel},
    router::use_router,
    session::Token,
    sign_in::take_fragment,
};

const SAVED: &str = "TenkaCloud.person";
pub const PENDING: &str = "TenkaCloud.pendingEntrance";

fn field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

#[derive(Clone, Copy)]
struct Lobby {
    portal: Portal,
    manual: RwSignal<bool>,
    ticket: RwSignal<String>,
    name: RwSignal<String>,
    session: RwSignal<Option<Value>>,
    view: RwSignal<Option<Value>>,
    error: RwSignal<String>,
    busy: RwSignal<bool>,
    pass: RwSignal<Option<Value>>,
    organization: StoredValue<Option<String>>,
}
impl Lobby {
    fn send(self, body: Option<Value>) {
        if self.busy.get_untracked() {
            return;
        }
        let session = self.session.get_untracked();
        let base = self.portal.config().base;
        let renewing = session.as_ref().is_some_and(|s| {
            s["expiresAt"]
                .as_i64()
                .is_some_and(|n| n <= tenkacloud_ui::time::now())
        });
        let token = session.as_ref().map_or(Token::Cookie, |s| {
            Token::Key(field(s, if renewing { "remember" } else { "token" }))
        });
        let api = Api::new(&base, token);
        let call = if session.is_none() {
            let ticket = self.ticket.get_untracked();
            let name = self.name.get_untracked();
            let client = Kept::Always
                .get("TenkaCloud.joinId")
                .unwrap_or_else(|| browser::random_hex(32));
            if client.chars().all(|c| c == '0') {
                self.error.set(use_t().text("join.browser"));
                return;
            }
            Kept::Always.set("TenkaCloud.joinId", &client);
            Call::post("portal/entrance").json(json!({"name":name,"ticket":ticket.trim(),"organization":self.organization.get_value(),"clientId":client}))
        } else if renewing {
            Call::post("portal/person").json(json!({"action":"resume"}))
        } else if let Some(body) = body {
            Call::post("portal/person").json(body)
        } else {
            Call::get("portal/person")
        };
        self.busy.set(true);
        self.error.set(String::new());
        spawn_local(async move {
            let reply = api.send::<Value>(call).await;
            if self.busy.try_set(false).is_some() {
                return;
            }
            match reply {
                Ok(answer) if answer["needsName"] == true => self.manual.set(false),
                Ok(answer) if answer.get("signIn").is_some() => {
                    Kept::Tab.set(PENDING,&json!({"ticket":self.ticket.get_untracked(),"name":self.name.get_untracked(),"organization":self.organization.get_value()}).to_string());
                    if let Err(error) = tenkacloud_ui::sign_in::leave(
                        &base,
                        tenkacloud_ui::sign_in::Door::Portal,
                        &field(&answer, "signIn"),
                    )
                    .await
                    {
                        Kept::Tab.remove(PENDING);
                        self.error.set(error);
                    }
                }
                Ok(answer) if session.is_none() || renewing => {
                    Kept::Always.set(SAVED, &answer.to_string());
                    self.session.set(Some(answer));
                    self.send(None);
                }
                Ok(mut answer) => {
                    if !answer["transfer"].is_null() {
                        self.pass.set(Some(answer["transfer"].take()));
                    }
                    if self.view.with_untracked(|v| v.as_ref() != Some(&answer)) {
                        self.view.set(Some(answer));
                    }
                }
                Err(failure) => {
                    if failure.status() == 401 || failure.status() == 410 {
                        Kept::Always.remove(SAVED);
                        self.view.set(None);
                        self.session.set(None);
                    }
                    self.error.set(failure.to_string());
                }
            }
        });
    }
}

async fn share(url: String) -> bool {
    if let Some(window) = browser::window()
        && window.is_secure_context()
    {
        let nav = window.navigator();
        use wasm_bindgen::{JsCast, JsValue};
        let share = js_sys::Reflect::get(&nav, &JsValue::from_str("share"))
            .ok()
            .and_then(|s| s.dyn_into::<js_sys::Function>().ok());
        if let Some(share) = share {
            let data = js_sys::Object::new();
            if js_sys::Reflect::set(&data, &"url".into(), &url.as_str().into()).is_ok()
                && let Ok(promise) = share.call1(&nav, &data)
                && let Ok(promise) = promise.dyn_into::<js_sys::Promise>()
            {
                return wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
            }
        }
    }
    browser::copy(&url).await
}

#[component]
fn Transfer(pass: Value, state: Value) -> impl IntoView {
    let t = use_t();
    let url = address(&browser::origin(), pass["organization"].as_str());
    let personal = StoredValue::new(format!("{url}#continue={}", field(&pass, "link")));
    let sent = RwSignal::new(None);
    let send = move |()| {
        spawn_local(async move {
            sent.try_set(Some(share(personal.get_value()).await));
        })
    };
    view! {<Panel title=t.at("join.pc")>
     <div class="stack">
     {if state["team"].is_string(){
        view!{<strong>{t.at("join.your")}" "{field(&state,"team")}</strong>}.into_any()
     }else{t.at(if state["waiting"]=="draw"{"join.draw"}else{"join.wait"}).into_any()}}
     {short(&url).map(|typed|view!{<strong>{typed.to_owned()}</strong><h2>{field(&pass,"code")}</h2>})}
     <p>{t.at("join.ten")}</p>
     <Button kind=Kind::Primary press=send>{t.at("join.send")}</Button>
     {move||sent.get().map(|ok|if ok{t.text("join.sent")}else{personal.get_value()})}
     </div>
    </Panel>}
}

#[component]
fn Waiting(lobby: Lobby, state: Value) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let options = state["teams"].as_array().cloned().unwrap_or_default();
    let selected = field(&state, "selected");
    let chosen = RwSignal::new(if selected.is_empty() {
        options.first().map(|x| field(x, "id")).unwrap_or_default()
    } else {
        selected.clone()
    });
    let team = field(&state, "team");
    let peers = state["peers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let playing = state["live"] == true && !team.is_empty();
    let choose = state["choose"] == true;
    let mobile = browser::window()
        .and_then(|w| w.inner_width().ok()?.as_f64())
        .is_some_and(|w| w <= 600.);
    let change = RwSignal::new(team.is_empty());
    let start = move |()| {
        let Some(session) = lobby.session.get_untracked() else {
            return;
        };
        lobby.busy.set(true);
        spawn_local(async move {
            let result = lobby.portal.enter_person(&session).await;
            lobby.busy.try_set(false);
            match result {
                Ok(()) => router.replace("/problems"),
                Err(error) => {
                    lobby.error.try_set(error.to_string());
                }
            }
        });
    };
    let pick = move |()| {
        lobby.send(Some(
            json!({"action":"choose","team":chosen.get_untracked()}),
        ));
        if !selected.is_empty() {
            change.set(false);
        }
    };
    let opts=options.into_iter().map(move|v|{
  let id=field(&v,"id");
  view!{<option selected=id==chosen.get_untracked() value=id>{field(&v,"name")}" · "{v["count"].to_string()}</option>}
 }).collect_view();
    let ended = state["ended"] == true;
    let has_team = !team.is_empty();
    view! {<Panel title=Signal::stored(field(&state,"event"))>
     <div class="stack">
     <p>{field(&state,"name")}</p>
     {has_team.then(||view!{<h2>{t.at("join.your")}" "{team}</h2><p>{peers}</p>})}
     {if ended {t.at("join.ended").into_any()}else if playing{view!{
       <Button kind=if mobile{Kind::Normal}else{Kind::Primary} busy=lobby.busy press=start>{t.at("join.play")}</Button>
     }.into_any()}else if !has_team && !choose{t.at(if state["waiting"]=="draw"{"join.draw"}else{"join.wait"}).into_any()}
     else if has_team{t.at("join.start").into_any()}else{().into_any()}}
     {choose.then(||view!{
       <div hidden=move||!change.get()>
        <label class="stack">{t.at("join.choose")}<select on:change=move|e|chosen.set(event_target_value(&e))>{opts}</select></label>
        <Button kind=Kind::Primary busy=lobby.busy press=pick>{t.at("join.select")}</Button>
       </div>
       {move||(!change.get()).then(||view!{<Button press=move|()|change.set(true)>{t.at("join.change")}</Button>})}
     })}
     {(!ended && (has_team || !choose)).then(||view!{
       {move||(!choose || !change.get()).then(||view!{<Button kind=if mobile{Kind::Primary}else{Kind::Normal} busy=lobby.busy press=move|()|lobby.send(Some(json!({"action":"transfer"})))>{t.at(if mobile{"join.pc"}else{"join.other_pc"})}</Button>})}
     })}
     </div>
    </Panel>}
}

#[component]
pub fn Join(#[prop(default = false)] embedded: bool) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let pending = Kept::Tab
        .get(PENDING)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    Kept::Tab.remove(PENDING);
    let continuation = take_fragment("continue");
    let personal = continuation.is_some();
    let ticket = continuation
        .or_else(|| take_fragment("join"))
        .or_else(|| pending.as_ref().map(|p| field(p, "ticket")))
        .unwrap_or_default();
    let org = router.parts().get(1).cloned().or_else(|| {
        pending
            .as_ref()?
            .get("organization")?
            .as_str()
            .map(str::to_owned)
    });
    let saved = Kept::Always
        .get(SAVED)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|s| {
            s["remember"].is_string()
                || s["expiresAt"]
                    .as_i64()
                    .is_some_and(|n| n > tenkacloud_ui::time::now())
        });
    let session = saved.filter(|s| {
        ticket.is_empty()
            || (!personal && s["eventId"].as_str().is_some_and(|id| ticket.ends_with(id)))
    });
    let manual = RwSignal::new(ticket.is_empty());
    let lobby = Lobby {
        manual,
        portal,
        ticket: RwSignal::new(ticket),
        name: RwSignal::new(
            pending
                .as_ref()
                .map(|v| field(v, "name"))
                .unwrap_or_default(),
        ),
        session: RwSignal::new(session),
        view: RwSignal::new(None),
        busy: RwSignal::new(false),
        error: RwSignal::new(String::new()),
        pass: RwSignal::new(None),
        organization: StoredValue::new(org),
    };
    let resume = pending.is_some();
    Effect::new(move || {
        if personal || resume || lobby.session.with_untracked(Option::is_some) {
            lobby.send(None);
        }
        browser::every(20000, move || {
            if browser::is_seen() && lobby.session.with_untracked(Option::is_some) {
                lobby.send(None)
            }
        });
    });
    let body = move || {
        if let Some(pass) = lobby.pass.get()
            && let Some(state) = lobby.view.get()
        {
            return view!{<Transfer pass=pass state=state/><Button press=move|()|lobby.pass.set(None)>{t.at("join.back")}</Button>}.into_any();
        }
        if let Some(state) = lobby.view.get() {
            return view! {<Waiting lobby=lobby state=state/>}.into_any();
        }
        if lobby.session.with(Option::is_some) {
            return view! {<Loading/>}.into_any();
        }
        view!{<Panel title=t.at("join.title")>
   <div class="stack">
   {move||if manual.get(){view!{<label class="stack">{t.at("join.code")}<input maxlength="8" autocomplete="off" prop:value=lobby.ticket on:input=move|e|lobby.ticket.set(event_target_value(&e)) /><small>{t.at("join.hint")}</small></label>}.into_any()}else{
    view!{<label class="stack">{t.at("join.name")}<input maxlength="50" prop:value=lobby.name on:input=move|e|lobby.name.set(event_target_value(&e))/></label>}.into_any()}}
   <Button busy=lobby.busy kind=Kind::Primary press=move|()|lobby.send(None)>{t.at("join.enter")}</Button>
   </div>
  </Panel>}.into_any()
    };
    view! {<div class=if embedded{"stack"}else{"join-page stack"}>{(!embedded).then(||view!{<strong>"TenkaCloud"</strong>})}<p role="alert">{lobby.error}</p>{body}</div>}
}
