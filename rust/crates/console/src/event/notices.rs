//! What organizers tell all participants.

use leptos::prelude::*;
use serde_json::json;
use tenkacloud_core::js::length;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Choice, Dialog, Field, Kind, Line, Notice, Panel, Tone};

use super::{plainly, use_watched};
use crate::model::Status;

const TITLE: usize = 120;
const BODY: usize = 2000;

#[component]
fn Writing(open: RwSignal<bool>, sent: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let title = RwSignal::new(String::new());
    let body = RwSignal::new(String::new());
    let severity = RwSignal::new("info".to_owned());
    let too_long = move |text: RwSignal<String>, most: usize, key: &'static str| {
        Signal::derive(move || {
            let is_long = text.with(|text| length(text) > most);
            is_long.then(|| t.fill(key, [("max", most.to_string())]))
        })
    };
    let title_wrong = too_long(title, TITLE, "send_notification.title_invalid");
    let body_wrong = too_long(body, BODY, "send_notification.body_invalid");
    let fits = |text: RwSignal<String>, most| text.with(|text| (1..=most).contains(&length(text)));
    let off = move || watched.off().get() || !fits(title, TITLE) || !fits(body, BODY);
    let send = move |()| {
        let notice = json!({
            "title": title.get_untracked(),
            "body": body.get_untracked(),
            "severity": severity.get_untracked(),
        });
        let call = watched.call(Call::post, "notifications").json(notice);
        watched.make("notify", call, plainly, move || {
            open.set(false);
            title.set(String::new());
            body.set(String::new());
            sent.set(true);
        });
    };
    let about = move |key: &'static str, most: usize| {
        Signal::derive(move || t.fill(key, [("max", most.to_string())]))
    };
    let levels = move || {
        vec![
            ("info".to_owned(), t.text("send_notification.severity_info")),
            (
                "warning".to_owned(),
                t.text("send_notification.severity_warning"),
            ),
        ]
    };
    let failed = move || {
        watched.failed.get().map(|failed| {
            view! {
                <Notice tone=Tone::Bad title=t.at("send_notification.error_header")>
                    {failed}
                </Notice>
            }
        })
    };
    view! {
        {failed}
        <Field
            label=t.at("send_notification.title_label")
            about=about("send_notification.title_description", TITLE)
            wrong=title_wrong
        >
            <Line text=title example=t.text("send_notification.title_placeholder") />
        </Field>
        <Field
            label=t.at("send_notification.body_label")
            about=about("send_notification.body_description", BODY)
            wrong=body_wrong
        >
            <textarea
                rows="6"
                placeholder=t.text("send_notification.body_placeholder")
                prop:value=body
                on:input=move |event| body.set(event_target_value(&event))
            ></textarea>
        </Field>
        <Field label=t.at("send_notification.severity_label")>
            <Choice
                options=Signal::derive(levels)
                chosen=severity
                choose=move |level| severity.set(level)
            />
        </Field>
        <div class="row end">
            <Button press=move |()| open.set(false)>{t.at("send_notification.cancel")}</Button>
            <Button
                kind=Kind::Primary
                off=Signal::derive(off)
                busy=watched.is_busy("notify")
                press=send
            >
                {t.at("send_notification.submit")}
            </Button>
        </div>
    }
}

#[component]
pub fn Notices() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let status = watched.of(|event| event.status);
    let open = RwSignal::new(false);
    let sent = RwSignal::new(false);
    let reason = move || match status.get() {
        Status::Draft => Some("event_detail.notifications_draft_disabled"),
        Status::Teardown => Some("event_detail.notifications_teardown_disabled_teardown"),
        Status::Archived => Some("event_detail.notifications_teardown_disabled_archived"),
        _ => None,
    };
    let actions = move || {
        let write = move |()| {
            sent.set(false);
            watched.failed.set(None);
            open.set(true);
        };
        view! {
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || watched.off().get() || reason().is_some())
                press=write
            >
                {t.at("event_detail.notifications_send")}
            </Button>
        }
    };
    let done = move || {
        sent.get().then(|| {
            view! {
                <Notice
                    tone=Tone::Good
                    title=t.at("event_detail.notification_sent_header")
                    close=move |()| sent.set(false)
                >
                    {t.at("event_detail.notification_sent_body")}
                </Notice>
            }
        })
    };
    view! {
        {done}
        <Panel
            title=t.at("event_detail.notifications_header")
            about=t.at("event_detail.notifications_description")
            actions=actions
        >
            <p class="faint small">{t.at("event_detail.notifications_hint")}</p>
            {move || reason().map(|key| view! { <Notice>{t.text(key)}</Notice> })}
        </Panel>
        <Dialog
            title=t.at("send_notification.header")
            open=open
            close=move |()| open.set(false)
        >
            <Writing open=open sent=sent />
        </Dialog>
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::detail;
    use super::*;

    #[test]
    fn nobody_is_told_before_there_is_something_to_take_part_in() {
        detail(json!({ "status": "DRAFT" }), |_| {
            let page = view! { <Notices /> }.to_html();
            assert!(page.contains("disabled") && page.contains("Deploy 後に有効化"));
        });
        detail(json!({}), |watched| {
            assert!(
                !view! { <Notices /> }
                    .to_html()
                    .contains("Deploy 後に有効化")
            );
            watched.console.session.update(|session| {
                session.as_mut().expect("a session").may_change = false;
            });
            assert!(view! { <Notices /> }.to_html().contains("disabled"));
        });
    }
}
