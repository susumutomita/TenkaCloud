//! The private organizer view and a presentation containing only public information.
use crate::state::{Console, use_console};
use leptos::prelude::*;
use leptos::task::spawn_local;
use qrcode::{Color, QrCode};
use serde_json::{Value, json};
use tenkacloud_ui::{
    browser,
    entrance::{address, short},
    http::Call,
    i18n::use_t,
    parts::{Button, Dialog, Kind, Loading, More, Panel},
    router::use_router,
};

pub fn available(console: Console) -> bool {
    let config = console.config();
    !config.in_page && config.portal != browser::origin()
}

fn label(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_owned()
}
fn list(v: &Value, k: &str) -> Vec<Value> {
    v[k].as_array().cloned().unwrap_or_default()
}

#[derive(Clone, Copy)]
struct Desk {
    id: StoredValue<String>,
    present: bool,
    console: Console,
    room: RwSignal<Option<Value>>,
    busy: RwSignal<bool>,
    error: RwSignal<String>,
    pass: RwSignal<Option<Value>>,
    targets: StoredValue<std::collections::BTreeMap<String, String>>,
    count: RwSignal<String>,
    size: RwSignal<bool>,
    confirm: RwSignal<bool>,
    starting: RwSignal<bool>,
}
impl Desk {
    fn request(self, body: Option<Value>) {
        let read = body.is_none();
        if self.busy.get_untracked() {
            return;
        }
        let moved = body
            .as_ref()
            .filter(|data| data["action"] == "move")
            .map(|data| (label(data, "person"), label(data, "team")));
        let id = self.id.get_value();
        let path = format!("events/{id}/entrance");
        let call = match body {
            Some(data) if data["action"] == "prepare" => {
                Call::post(format!("events/{id}/deploy")).json(json!({}))
            }
            Some(data) => Call::post(path).json(data),
            None if self.present => Call::get(path).query("present", "true"),
            None => Call::get(path),
        };
        self.busy.set(true);
        if !read {
            self.error.set(String::new());
        }
        spawn_local(async move {
            let reply = self.console.send::<Value>(call).await;
            if self.busy.try_set(false).is_some() {
                return;
            }
            match reply {
                Ok(mut room) => {
                    if room.get("enqueued").is_some() {
                        self.request(None);
                        return;
                    }
                    if !room["transfer"].is_null() {
                        self.pass.set(Some(room["transfer"].take()));
                    }
                    if let Some((id, team)) = moved {
                        self.targets.update_value(|targets| {
                            if targets.get(&id) == Some(&team) {
                                targets.remove(&id);
                            }
                        });
                    }
                    if room["live"] == true {
                        self.starting.set(false);
                    }
                    if self.room.with_untracked(|old| {
                        old.as_ref().is_none_or(|old| old.get("mode").is_none())
                    }) {
                        self.count.set(list(&room, "teams").len().to_string());
                    }
                    if self.room.with_untracked(|old| old.as_ref() != Some(&room)) {
                        self.room.set(Some(room));
                    }
                }
                Err(failure) => self.error.set(failure.to_string()),
            }
        });
    }
    fn send(self, data: Value) {
        self.request(Some(data));
    }
}

#[component]
fn Setup(desk: Desk, aws: bool) -> impl IntoView {
    let t = use_t();
    let mode = RwSignal::new("choose");
    let roster = RwSignal::new(String::new());
    let confirm = RwSignal::new(false);
    let option = move |value: &'static str, key: &'static str| {
        view! {
          <label class="row"><input type="radio" name="mode" prop:checked=move|| mode.get()==value on:change=move |_|mode.set(value)/>{t.at(key)}</label>
        }
    };
    let open = move |()| {
        desk.send(json!({"action":"open","mode":mode.get_untracked(),"roster":roster.get_untracked(),"confirmAccounts":confirm.get_untracked()}))
    };
    view! {<Panel title=t.at("room.method")>
     <div class="stack">
      {option("choose","room.choose")}{option("roster","room.roster")}{option("draw","room.draw")}
      {move||(mode.get()=="roster").then(||view!{
        <label class="stack">{t.at("room.paste")}<textarea rows="6" placeholder="Akira&#9;Blue" prop:value=roster on:input=move|e|roster.set(event_target_value(&e))></textarea></label>
        {aws.then(||view!{<label><input type="checkbox" on:change=move|e|confirm.set(event_target_checked(&e))/>{t.at("room.aws")}</label>})}
      })}
      <div><Button kind=Kind::Primary busy=desk.busy press=open>{t.at("room.open")}</Button></div>
     </div>
    </Panel>}
}

fn qr(link: &str) -> AnyView {
    let Ok(code) = QrCode::new(link.as_bytes()) else {
        return view! {<p>{link.to_owned()}</p>}.into_any();
    };
    let width = code.width();
    let mut path = String::new();
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == Color::Dark {
                path.push_str(&format!("M{} {}h1v1h-1z", x + 4, y + 4));
            }
        }
    }
    let view_box = format!("0 0 {0} {0}", width + 8);
    view!{<svg viewBox=view_box width="300" height="300" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="white"/><path d=path fill="black"/></svg>}.into_any()
}

#[component]
fn Guests(desk: Desk, room: Value, resolve: bool) -> impl IntoView {
    let t = use_t();
    let teams = StoredValue::new(list(&room, "teams"));
    let mut people = list(&room, "people");
    people.sort_by_key(|p| p["team"].is_string());
    let waiting = people.iter().filter(|p| p["team"].is_null()).count();
    let rows=people.into_iter().enumerate().map(move|(index,p)|{
  let id=StoredValue::new(label(&p,"id"));
  let chosen=label(&p,"team");
  let reason=match p["waiting"].as_str(){Some("claimed")=>"room.claimed",Some("unknown")=>"room.unknown",Some("late")=>"room.late",_=>"room.waiting"};
  let saved = desk.targets.with_value(|targets| targets.get(&id.get_value()).cloned());
  let target = RwSignal::new(teams.with_value(|teams| {
      saved.filter(|value| teams.iter().any(|team| team["id"] == *value))
          .or_else(|| (!chosen.is_empty()).then_some(chosen))
          .or_else(|| teams.first().map(|team| label(team, "id")))
          .unwrap_or_default()
  }));
  let opts=teams.get_value().into_iter().map(move|team|{
    let value=label(&team,"id");
    view!{<option selected=value==target.get_untracked() value=value>{label(&team,"name")}</option>}
  }).collect_view();
  view!{<div class="row">
   <strong>{label(&p,"name")}</strong>
   {p["team"].is_null().then(||view!{<span>{t.at(reason)}</span>})}
   <select aria-label=t.at("room.team") on:change=move|e|{
    let value=event_target_value(&e);
    desk.targets.update_value(|targets|{targets.insert(id.get_value(),value.clone());});
    target.set(value);
   }>{opts}</select>
   <Button kind=if resolve && index==0{Kind::Primary}else{Kind::Normal} press=move|()|desk.send(json!({"action":"move","person":id.get_value(),"team":target.get_untracked()}))>{t.at("room.assign")}</Button>
   <Button press=move|()|desk.send(json!({"action":"transfer","person":id.get_value()}))>{t.at("room.transfer")}</Button>
   <Button press=move|()|desk.send(json!({"action":"remove","person":id.get_value()}))>{t.at("room.remove")}</Button>
  </div>}
 }).collect_view();
    view! {
     <Panel title=t.at("room.people")>
      <p>{t.at("room.waiting")}" · "{waiting}</p>
      <div class="stack">{rows}</div>
     </Panel>
    }
}

#[component]
fn Gathering(desk: Desk, room: Value, present: bool, copied: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let base = desk.console.config().portal;
    let local = base.starts_with("http://127.0.0.1:") || base.starts_with("http://localhost:");
    let url = address(&base, room["organization"].as_str());
    let link = StoredValue::new(format!("{url}#join={}", label(&room, "link")));
    let open = room["open"] == true;
    let live = room["live"] == true;
    let draw = room["mode"] == "draw";
    let people = list(&room, "people");
    let total = room["total"].as_u64().map_or(people.len(), |n| n as usize);
    let assigned = people.iter().filter(|p| p["team"].is_string()).count();
    let teams = list(&room, "teams");
    let empty = empty_teams(&room);
    let counts=teams.iter().map(|team|view!{<span class="room-count">{label(team,"name")}" · "{team["count"].to_string()}</span>}).collect_view();
    let can_draw = room["canDraw"] == true;
    let draw_needed = can_draw && assigned == 0 && room["prepare"] != true;
    let ready = room["ready"] == true;
    let prepare = room["prepare"] == true;
    let resolve = total > assigned && !prepare && (live || room["mode"] == "roster");
    let manual = RwSignal::new(false);
    let copy = move |()| {
        spawn_local(async move {
            if browser::copy(&link.get_value()).await {
                copied.try_set(true);
            } else {
                manual.try_set(true);
            }
        })
    };
    let (count, size, confirm) = (desk.count, desk.size, desk.confirm);
    let redraw = move |()| {
        let input = count.get_untracked().parse::<usize>().unwrap_or_default();
        let key = if size.get_untracked() {
            "size"
        } else {
            "count"
        };
        desk.send(json!({"action":"draw",key:input,"confirmAccounts":confirm.get_untracked()}))
    };
    let start = move |()| {
        desk.error.set(String::new());
        desk.starting.set(true);
    };
    let invite = move || open && total == 0 && !live && !prepare;
    let show = move |()| {
        if let Some(tab) = browser::Tab::open() {
            tab.show(&format!(
                "{}/events/{}/project",
                browser::origin(),
                desk.id.get_value()
            ));
        } else {
            desk.error.set(t.text("room.popup"));
        }
    };
    let presentation = if present {
        let result = draw.then(|| {
            teams
                .iter()
                .map(|team| {
                    let group = people
                        .iter()
                        .filter(|p| p["team"] == team["id"])
                        .map(|p| label(p, "name"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    view! {<p><b>{label(team,"name")}</b>" "{group}</p>}
                })
                .collect_view()
        });
        let close = window_event_listener(leptos::ev::keydown, move |e| {
            if e.key() == "Escape"
                && let Some(window) = browser::window()
            {
                let _ = window.close();
            }
        });
        on_cleanup(move || close.remove());
        Some(
            view! {<div class="room-stage"><h1>{label(&room,"event")}</h1>
             {open.then(||view!{ {qr(&link.get_value())} {short(&url).map(|s|view!{<h2>{s.to_owned()}</h2>})}<h2>{t.at("room.code")}</h2><h1>{label(&room,"code")}</h1> })}
             <p>{t.at("room.people")}" · "{total}</p><div class="room-results">{result}</div>
            </div>},
        )
    } else {
        None
    };
    if let Some(stage) = presentation {
        return stage.into_any();
    }
    let event = label(&room, "event");
    let event_code = label(&room, "code");
    let aws = room["aws"] == true;
    view!{<div class="stack">
  <Panel title=Signal::stored(event)>
   <div class="stack">
   <h2>{t.at("room.people")}" · "{total}"　"{t.at("room.waiting")}" · "{total-assigned}"　"{t.at("room.empty")}" · "{empty}</h2>
   <div class="row">{counts}</div>
   {(open && !local).then(||view!{<p>{t.at("room.code")}" · "{event_code}</p>})}
   {local.then(||view!{<p>{t.at("room.lan")}</p>})}
   <div class="row">
   {open.then(||view!{
    {move||view!{<Button kind=if invite(){Kind::Primary}else{Kind::Normal} press=copy>{t.at(if copied.get(){"room.copied"}else{"room.copy"})}</Button>}}
    {(!local).then(||view!{<Button press=show>{t.at("room.show")}</Button>})}
    <Button press=move|()|desk.send(json!({"action":"close"}))>{t.at("room.close")}</Button>
   })}
   <Button kind=if !resolve && !open && assigned==0 && !live && !prepare && (!draw_needed||total==0) {Kind::Primary}else{Kind::Normal} press=move|()|{copied.set(false);desk.send(json!({"action":"replace"}));}>{t.at("room.replace")}</Button>
   </div>
   {move||manual.get().then(||view!{<label class="stack">{t.at("event_create.copy_failed")}<input class="room-link" readonly value=link.get_value()/></label>})}
   {can_draw.then(||view!{<div class="row">
     <select on:change=move|e|size.set(event_target_value(&e)=="size")><option selected=!size.get_untracked() value="count">{t.at("room.count")}</option><option selected=size.get_untracked() value="size">{t.at("room.size")}</option></select>
     <input aria-label=t.at("room.count") type="number" min="1" max="40" prop:value=count on:input=move|e|count.set(event_target_value(&e))/>
     {move||view!{<Button kind=if draw_needed && !invite() && total!=0{Kind::Primary}else{Kind::Normal} off=Signal::stored(total==0) press=redraw>{t.at(if assigned==0{"room.lottery"}else{"room.again"})}</Button>}}
     {aws.then(||view!{<More title=t.at("event_create.more_settings")><label><input type="checkbox" prop:checked=confirm on:change=move|e|confirm.set(event_target_checked(&e))/>{t.at("room.aws")}</label></More>})}
   </div>})}
   <div class="row">
   {if live{view!{<Button kind=if resolve{Kind::Normal}else{Kind::Primary} press=move|()|router.go(&format!("/events/{}",desk.id.get_value()))>{t.at("event_create.continue_event")}</Button>}.into_any()}
    else if prepare{view!{<span>{t.at("event_create.deploy_modal_alert_body")}</span><Button kind=Kind::Primary press=move|()|desk.send(json!({"action":"prepare"}))>{t.at("event_create.deploy_modal_now")}</Button>}.into_any()}
    else{view!{ {(!ready).then(||view!{<span>{t.at("next_step.deploying_header")}</span>})}
      {move||view!{<Button kind=if !invite() && !draw_needed && assigned!=0 && !resolve{Kind::Primary}else{Kind::Normal} off=Signal::stored(!ready||assigned==0) press=start>{t.at("event_create.start_event")}</Button>}}
    }.into_any()}}
   </div></div>
  </Panel>
  <Guests desk=desk room=room resolve=resolve/>
 </div>}.into_any()
}

fn empty_teams(room: &Value) -> usize {
    let total = room["capacity"].as_u64().unwrap_or_default() as usize;
    total.saturating_sub(
        list(room, "teams")
            .iter()
            .filter(|t| t["count"] != 0)
            .count(),
    )
}

#[component]
fn StartEntrance(desk: Desk) -> impl IntoView {
    let t = use_t();
    let room = desk.room.get_untracked().unwrap_or_default();
    let reserved = room["reservedEnd"].as_str().map(str::to_owned);
    let submit = move |minutes: Option<u32>| {
        let empty = desk
            .room
            .with_untracked(|room| room.as_ref().map_or(0, empty_teams));
        if empty > 0
            && !browser::window()
                .and_then(|w| {
                    w.confirm_with_message(&format!("{} ({empty})", t.text("room.exclude")))
                        .ok()
                })
                .unwrap_or(false)
        {
            return;
        }
        let mut data = json!({"action":"start","confirmEmpty":empty>0});
        if let Some(minutes) = minutes {
            data["durationMinutes"] = minutes.into();
        }
        desk.send(data);
    };
    view! {
        <p role="alert">{desk.error}</p>
        <crate::event::StartChoice open=desk.starting reserved=reserved is_shared={room["shared"]==true}
          off=Signal::derive(move||desk.busy.get()||!desk.console.may_change()) busy=desk.busy.into() submit=submit/>
    }
}

#[component]
pub fn Entrance(id: String, #[prop(optional)] present: bool) -> impl IntoView {
    let t = use_t();
    let desk = Desk {
        id: StoredValue::new(id),
        present,
        console: use_console(),
        room: RwSignal::new(None),
        busy: RwSignal::new(false),
        error: RwSignal::new(String::new()),
        pass: RwSignal::new(None),
        targets: StoredValue::new(Default::default()),
        count: RwSignal::new(String::new()),
        size: RwSignal::new(false),
        confirm: RwSignal::new(false),
        starting: RwSignal::new(false),
    };

    let copied = RwSignal::new(false);
    Effect::new(move || {
        desk.request(None);
        browser::every(5000, move || {
            if browser::is_seen() {
                desk.request(None)
            }
        });
    });
    let body = move || match desk.room.get() {
        None => view! {<Loading/>}.into_any(),
        Some(room) if present && room.get("mode").is_none() => ().into_any(),
        Some(room) if room.get("mode").is_none() => {
            view! {<Setup desk=desk aws={room["aws"]==true}/>}.into_any()
        }
        Some(room) => {
            view! {<Gathering desk=desk room=room present=present copied=copied/>}.into_any()
        }
    };
    view! {<div class="stack">
     {move||(!present).then(||view!{<p role="alert">{desk.error}</p>
      {move||desk.pass.get().map(|pass|{
       let base=address(&desk.console.config().portal,pass["organization"].as_str());
       view!{<Panel title=t.at("room.transfer")><p class="room-link">{format!("{}#continue={}",base,label(&pass,"link"))}</p>
        {short(&base).map(|s|view!{<p>{s.to_owned()}" · "{label(&pass,"code")}</p>})}
        <Button press=move|()|desk.pass.set(None)>{t.at("room.hide")}</Button></Panel>}
      })}})}
     {body}
     <Dialog title=t.at("event_detail.start_now_header") open=desk.starting close=move|()|desk.starting.set(false)>
         <StartEntrance desk=desk/>
     </Dialog>
    </div>}
}
