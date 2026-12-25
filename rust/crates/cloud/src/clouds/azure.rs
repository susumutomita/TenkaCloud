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
    Answer, Api, OWNER, Order, Output, Phase, Provider, Token, address, json, plain, reason,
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

fn outputs(properties: &Value) -> Vec<Output> {
    let outputs = properties["outputs"].as_object().into_iter().flatten();
    let outputs = outputs.filter_map(|(name, output)| {
        let kind = output["type"].as_str().unwrap_or_default();
        let sensitive = kind.to_ascii_lowercase().starts_with("secure");
        Output::new(name, output.get("value"), sensitive)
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
            fail!("The deployment stack {name} does not belong to job {owner}.");
        }
        let properties = &stack["properties"];
        let state = properties["provisioningState"].as_str().unwrap_or_default();
        Ok(match state.to_ascii_lowercase().as_str() {
            "succeeded" => Phase::Ready(outputs(properties)),
            "failed" | "canceled" => Phase::Failed(failure(properties)),
            "deleting" | "deletingresources" => Phase::Deleting,
            _ => Phase::Working,
        })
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
