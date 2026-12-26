//! Azure Deployment Stacks: one template whose resources are removed together.

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tenkacloud_core::connections::Azure;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_https::message::Request;
use url::Url;
use url::form_urlencoded::Serializer;

use super::provider::{
    Answer, Api, OWNER, Order, Output, Phase, Provider, Token, address, decided, json, plain,
    reason,
};

const VERSION: &str = "2024-03-01";
const LOCATION: &str = "japaneast";

pub(super) struct Stacks {
    pub api: Api,
    pub connection: Azure,
    pub token: Token,
}

impl Stacks {
    async fn token(&self) -> Result<String> {
        let now = self.api.platform.now();
        if let Some(token) = self.token.current(now) {
            return Ok(token);
        }
        let Azure {
            azure_tenant_id,
            client_id,
            client_secret,
            ..
        } = &self.connection;
        let url = format!("https://login.microsoftonline.com/{azure_tenant_id}/oauth2/v2.0/token");
        let form = Serializer::new(String::new())
            .append_pair("grant_type", "client_credentials")
            .append_pair("client_id", client_id)
            .append_pair("client_secret", client_secret)
            .append_pair("scope", "https://management.azure.com/.default")
            .finish();
        let request = Request::post(address(&url)?, form)
            .header("content-type", "application/x-www-form-urlencoded");
        let answer = self.api.send(request).await?;
        let body = self.api.accept("to sign in", answer)?;
        let Some(token) = body["access_token"]
            .as_str()
            .filter(|token| !token.is_empty())
        else {
            fail!("Azure returned no access token.");
        };
        let seconds = body["expires_in"].as_i64().unwrap_or_default();
        self.token.keep(token.to_owned(), now + seconds * 1000);
        Ok(token.to_owned())
    }

    fn stack(&self, name: &str) -> Result<Url> {
        let Azure {
            subscription_id,
            resource_group,
            ..
        } = &self.connection;
        address(&format!(
            "https://management.azure.com/subscriptions/{subscription_id}/resourceGroups/{resource_group}/providers/Microsoft.Resources/deploymentStacks/{name}?api-version={VERSION}"
        ))
    }

    async fn send(&self, request: Request) -> Result<Answer> {
        let token = self.token().await?;
        let request = request.header("authorization", format!("Bearer {token}"));
        self.api.send(request).await
    }
}

fn secure(output: &Value) -> bool {
    let kind = output["type"].as_str().unwrap_or_default();
    kind.to_ascii_lowercase().starts_with("secure")
}

/// The published interface leaves open how an output looks. Its example has plain values, and
/// deployments of Azure otherwise name the type next to the value.
fn outputs(returned: &Value, template: &Value) -> Vec<Output> {
    let outputs = returned.as_object().into_iter().flatten();
    let outputs = outputs.filter_map(|(name, output)| {
        let typed = output.as_object().is_some_and(|members| {
            let known = |name: &String| name == "type" || name == "value";
            output["type"].is_string() && members.keys().all(known)
        });
        let value = if typed {
            output.get("value")
        } else {
            Some(output)
        };
        let sensitive = secure(&template["outputs"][name]) || (typed && secure(output));
        Output::new(name, value, sensitive)
    });
    outputs.collect()
}

/// The innermost reason, which names the resource that failed.
fn failure(properties: &Value) -> String {
    let mut error = &properties["error"];
    while let Some(inner) = error["details"]
        .as_array()
        .and_then(|details| details.first())
    {
        error = inner;
    }
    let code = reason(&error["code"]);
    let message = reason(&error["message"]);
    match (code, message) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (one, other) => one.or(other).unwrap_or_else(|| "no reason given".into()),
    }
}

#[async_trait(?Send)]
impl Provider for Stacks {
    async fn look(&self, name: &str, owner: &str) -> Result<Phase> {
        let answer = self.send(plain("GET", self.stack(name)?)).await?;
        if answer.status == 404 {
            return Ok(Phase::Absent);
        }
        let stack = self.api.accept("the state of a deployment stack", answer)?;
        if stack["tags"][OWNER] != owner {
            let message = format!("The deployment stack {name} does not belong to job {owner}.");
            return Err(decided(message));
        }
        let properties = &stack["properties"];
        let state = properties["provisioningState"].as_str().unwrap_or_default();
        Ok(match state.to_ascii_lowercase().as_str() {
            "succeeded" => Phase::Ready,
            "failed" | "canceled" => Phase::Failed(failure(properties)),
            "deleting" => Phase::Deleting,
            // Also `deletingResources`: only what the stack no longer has.
            _ => Phase::Working,
        })
    }

    async fn outputs(&self, name: &str, body: &Value) -> Result<Vec<Output>> {
        let answer = self.send(plain("GET", self.stack(name)?)).await?;
        let stack = self
            .api
            .accept("the outputs of a deployment stack", answer)?;
        Ok(outputs(&stack["properties"]["outputs"], &body["template"]))
    }

    async fn deploy(&self, order: &Order<'_>) -> Result<()> {
        let parameters = order.parameters([
            "tenkacloudNamePrefix",
            "tenkacloudProblemId",
            "tenkacloudTeam",
        ]);
        let parameters = parameters.into_iter();
        let parameters: Map<String, Value> = parameters
            .map(|(name, value)| (name, json!({ "value": value })))
            .collect();
        let location = self.connection.location.as_deref().unwrap_or(LOCATION);
        let body = json!({
            "location": location,
            "tags": { OWNER: order.owner },
            "properties": {
                "template": order.body["template"],
                "parameters": parameters,
                "actionOnUnmanage": {
                    "resources": "delete",
                    "resourceGroups": "delete",
                    "managementGroups": "delete",
                },
                "denySettings": { "mode": "none" },
            },
        });
        let request = json("PUT", self.stack(order.name)?, &body);
        let answer = self.send(request).await?;
        self.api.accept("a new deployment stack", answer).map(drop)
    }

    /// Without these words Azure forgets the stack, and leaves all that it made behind.
    async fn remove(&self, name: &str) -> Result<()> {
        let mut url = self.stack(name)?;
        for kind in ["Resources", "ResourceGroups", "ManagementGroups"] {
            url.query_pairs_mut()
                .append_pair(&format!("unmanageAction.{kind}"), "delete");
        }
        let answer = self.send(plain("DELETE", url)).await?;
        if answer.status == 404 {
            return Ok(());
        }
        self.api
            .accept("to delete a deployment stack", answer)
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_found_with_and_without_its_type() {
        let template = json!({ "outputs": { "Key": { "type": "secureString" } } });
        let typed = json!({
            "Url": { "type": "String", "value": "https://a.example" },
            "Key": { "type": "SecureString", "value": "hidden" },
            "Withheld": { "type": "SecureString" },
            "Ports": { "type": "Object", "value": { "type": "tcp", "from": 1 } },
        });
        let direct = json!({
            "Url": "https://a.example", "Key": "hidden", "Withheld": null,
            "Ports": { "type": "tcp", "from": 1 },
        });
        for returned in [typed, direct] {
            let found = outputs(&returned, &template).into_iter();
            let mut found: Vec<_> = found.map(|it| (it.name, it.value, it.sensitive)).collect();
            found.sort();
            let expected = [
                ("Key", "hidden", true),
                ("Ports", r#"{"type":"tcp","from":1}"#, false),
                ("Url", "https://a.example", false),
            ];
            let expected = expected
                .map(|(name, value, sensitive)| (name.to_owned(), value.to_owned(), sensitive));
            assert_eq!(found, expected);
        }
    }
}
