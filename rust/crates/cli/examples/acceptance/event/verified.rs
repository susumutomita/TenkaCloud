//! Play every entry in the shipped list using the team's own account. Unknown
//! problem formats require a participant test before they can be shipped.
use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use super::{Entered, Event, Site, expect, field, parameter, receive};

pub async fn verified(host: &Site) -> Result<()> {
    let list: std::collections::BTreeMap<&'static str, &str> =
        serde_json::from_str(include_str!("../../../verified-simulators.json"))?;
    if list.is_empty() {
        fail!("No verified Simulator problems.");
    }
    for id in list.keys() {
        let draft = Event::draft_for(host, id, true).await?;
        let saved = host.organize("GET", &draft.path, Value::Null).await?;
        expect(
            "owner",
            &saved["problems"][0]["bundledSimulator"],
            &json!("Rust"),
        )?;
        let event = draft.deploy(host).await?;
        let result = play(host, &event).await;
        event.tear_down(host).await?;
        result?;
    }
    Ok(())
}

async fn play(host: &Site, event: &Event) -> Result<()> {
    let problem = event.problem(host, 0).await?;
    let answer = match event.problem {
        "hello-world" => {
            let name = field(&problem, "/stackOutputs/ParameterName")?;
            let (status, response) = parameter(host, event, &name).await?;
            if status != 200 {
                fail!("The participant could not read its parameter ({status}).");
            }
            response
                .pointer("/Parameter/Value")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        "kintone-aruaru" => practice(&field(&problem, "/stackOutputs/PlayUrl")?).await?,
        _ => fail!("No release exercise for {}", event.problem),
    };
    let Some(answer) = answer else {
        fail!("The exercise did not finish.");
    };
    let result = event.submit(host, 0, &answer).await?;
    expect("submission", &result["kind"], &json!("ok"))?;
    expect(
        "points",
        &event.problem(host, 0).await?["score"],
        &json!(100),
    )
}

/// Use the local practice form only. Do not configure a tenant.
async fn practice(link: &str) -> Result<Option<String>> {
    let entered = Entered::by(link).await?;
    let mut state = Value::Null;
    for mut action in [
        json!({"do":"start"}),
        json!({"do":"open","page":"app"}),
        json!({"do":"set","key":"recordDeletable","value":false}),
        json!({"do":"save"}),
        json!({"do":"open","page":"field"}),
        json!({"do":"set","key":"お名前","value":"READ"}),
        json!({"do":"save"}),
        json!({"do":"open","page":"record"}),
        json!({"do":"set","key":"guestView","value":false}),
        json!({"do":"save"}),
        json!({"do":"update"}),
    ] {
        action["ticket"] = state["ticket"].take();
        let request = entered.post("", "application/json", &action.to_string())?;
        let (status, next) = receive(request).await?;
        if status != 200 || next["mode"] != "practice" || next["phase"] != "ready" {
            fail!("Practice mode was unavailable ({status}).");
        }
        state = next;
    }
    Ok(state["code"].as_str().map(str::to_owned))
}
