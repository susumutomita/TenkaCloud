//! The page of AWS CloudFormation where the owner of an account creates the role that lets this
//! service in. Everything is filled in, so that nobody has to copy or to compare anything.

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{encode_uri_component, iso};
use url::Url;

/// Creates the role in one account.
const ACCOUNT: &str = "competitor-bootstrap.yaml";
/// Creates it in many accounts of an organization in AWS at once.
const ORGANIZATION: &str = "organization-bootstrap.json";

/// The role that an account needs.
pub struct Role<'a> {
    pub operator_account_id: &'a str,
    pub external_id: &'a str,
    pub name: &'a str,
}

impl Role<'_> {
    /// The address of the page, for the account that somebody is signed in to, or for `accounts` from
    /// the management account of their organization. `sign` lets AWS read a template.
    pub fn page(
        &self,
        templates: &Url,
        accounts: Option<&[String]>,
        region: &str,
        now: i64,
        sign: impl FnOnce(&Url) -> Result<String>,
    ) -> Result<String> {
        let (template, stack) = match accounts {
            None => (ACCOUNT, "tenkacloud-competitor".to_owned()),
            // Accounts that are added later get a stack of their own.
            Some(_) => {
                let digits = iso(now).replace(|one: char| !one.is_ascii_digit(), "");
                let minute = digits.get(..12).unwrap_or(&digits);
                (ORGANIZATION, format!("tenkacloud-accounts-{minute}"))
            }
        };
        let template = templates
            .join(template)
            .map_err(|_| Fault::internal("The address of the templates is invalid."))?;
        let mut parameters = vec![
            ("templateURL", sign(&template)?),
            ("stackName", stack),
            (
                "param_TenkaCloudAccountId",
                self.operator_account_id.to_owned(),
            ),
            ("param_ExternalId", self.external_id.to_owned()),
            ("param_RoleName", self.name.to_owned()),
        ];
        if let Some(accounts) = accounts {
            parameters.push(("param_Accounts", accounts.join(",")));
        }
        let parameters = parameters.iter();
        let parameters =
            parameters.map(|(name, value)| format!("{name}={}", encode_uri_component(value)));
        // No server sees what is behind the `#`.
        Ok(format!(
            "https://{region}.console.aws.amazon.com/cloudformation/home?region={region}#/stacks/create/review?{}",
            parameters.collect::<Vec<_>>().join("&")
        ))
    }
}

/// The names and contents of the templates, for the bucket of a service.
#[cfg(not(target_arch = "wasm32"))]
pub fn templates() -> Result<[(&'static str, String); 2]> {
    let account = include_str!("../../../../infrastructure/templates/competitor-bootstrap.yaml");
    Ok([
        (ACCOUNT, account.to_owned()),
        (ORGANIZATION, organization(account)?.to_string()),
    ])
}

/// A stack set that applies the template `account` to accounts of an organization.
#[cfg(not(target_arch = "wasm32"))]
fn organization(account: &str) -> Result<serde_json::Value> {
    use serde_json::json;

    let mut parameters = tenkacloud_yaml::document(account)?["Parameters"].clone();
    let passed: Vec<_> = parameters
        .as_object()
        .into_iter()
        .flat_map(serde_json::Map::keys)
        .map(|name| json!({ "ParameterKey": name, "ParameterValue": { "Ref": name } }))
        .collect();
    parameters["OrganizationalUnit"] = json!({
        "Type": "String",
        "AllowedPattern": "^(r-[a-z0-9]{4,32}|ou-[a-z0-9]{4,32}-[a-z0-9]{8,32})$",
        "ConstraintDescription": "Begins with r- or ou-. AWS Organizations shows it next to the accounts.",
        "Description": "The root of your organization (r-...), or an organizational unit (ou-...) with all of these accounts. AWS Organizations shows it next to the accounts.",
    });
    parameters["Accounts"] = json!({
        "Type": "CommaDelimitedList",
        "Description": "The accounts that get the role. No other account of the organization is touched.",
    });
    parameters["SignedInTo"] = json!({
        "Type": "String",
        "AllowedValues": ["SELF", "DELEGATED_ADMIN"],
        "Default": "SELF",
        "Description": "SELF in the management account, DELEGATED_ADMIN in the account of a delegated administrator.",
    });
    Ok(json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "Lets a TenkaCloud service into many accounts of an organization at once. Deploy it in the management account. Deleting the stack takes the access back.",
        "Parameters": parameters,
        "Resources": { "Roles": {
            "Type": "AWS::CloudFormation::StackSet",
            "Properties": {
                "StackSetName": { "Ref": "AWS::StackName" },
                "Description": "The role that lets TenkaCloud into each account.",
                "PermissionModel": "SERVICE_MANAGED",
                "CallAs": { "Ref": "SignedInTo" },
                // An account that joins later is nobody's competitor yet.
                "AutoDeployment": { "Enabled": false },
                "Capabilities": ["CAPABILITY_NAMED_IAM"],
                "TemplateBody": account,
                "Parameters": passed,
                // An account that has the role already does not keep the others from getting it.
                "OperationPreferences": {
                    "FailureTolerancePercentage": 100, "MaxConcurrentPercentage": 100,
                },
                "StackInstancesGroup": [{
                    "DeploymentTargets": {
                        "OrganizationalUnitIds": [{ "Ref": "OrganizationalUnit" }],
                        "AccountFilterType": "INTERSECTION",
                        "Accounts": { "Ref": "Accounts" },
                    },
                    // A role belongs to the whole account, whatever region its stack is in.
                    "Regions": [{ "Ref": "AWS::Region" }],
                }],
            },
        } },
        "Outputs": { "StackSet": { "Value": { "Ref": "Roles" } } },
    }))
}

#[cfg(test)]
mod tests {
    use tenkacloud_core::organizer::COMPETITOR_ROLE;
    use tenkacloud_yaml::document;

    use super::*;

    #[test]
    fn opens_the_page_with_everything_filled_in() -> Result<()> {
        let templates = Url::parse("https://b.s3.ap-southeast-2.amazonaws.com/templates/").unwrap();
        let role = Role {
            operator_account_id: "999999999999",
            external_id: "tenkacloud-secret",
            name: "TenkaCloud-R+",
        };
        let page = |accounts| {
            role.page(
                &templates,
                accounts,
                "ap-southeast-2",
                1_790_726_400_123,
                |template| Ok(format!("{template}?X-Amz-Signature=a&b=c%2B")),
            )
        };
        let start = "https://ap-southeast-2.console.aws.amazon.com/cloudformation/home?region=ap-southeast-2#/stacks/create/review?templateURL=https%3A%2F%2Fb.s3.ap-southeast-2.amazonaws.com%2Ftemplates%2F";
        let values = "param_TenkaCloudAccountId=999999999999&param_ExternalId=tenkacloud-secret&param_RoleName=TenkaCloud-R%2B";
        assert_eq!(
            page(None)?,
            format!(
                "{start}competitor-bootstrap.yaml%3FX-Amz-Signature%3Da%26b%3Dc%252B&stackName=tenkacloud-competitor&{values}"
            )
        );
        let accounts = ["111111111111".to_owned(), "222222222222".to_owned()];
        assert_eq!(
            page(Some(&accounts))?,
            format!(
                "{start}organization-bootstrap.json%3FX-Amz-Signature%3Da%26b%3Dc%252B&stackName=tenkacloud-accounts-202609300000&{values}&param_Accounts=111111111111%2C222222222222"
            )
        );
        Ok(())
    }

    #[test]
    fn whoever_keeps_what_the_template_suggests_gets_the_role_that_is_expected() -> Result<()> {
        let [(_, account), (_, organization)] = templates()?;
        let account = document(&account)?;
        assert_eq!(
            account["Parameters"]["RoleName"]["Default"],
            COMPETITOR_ROLE
        );
        // The page of AWS would leave a value out that the template hides.
        for (name, parameter) in account["Parameters"].as_object().unwrap() {
            assert!(parameter["NoEcho"].is_null(), "{name}");
        }
        let organization: serde_json::Value = serde_json::from_str(&organization)?;
        let set = &organization["Resources"]["Roles"]["Properties"];
        let inner = set["TemplateBody"].as_str().unwrap();
        // What AWS takes at most.
        assert!(inner.len() <= 51_200);
        assert_eq!(document(inner)?, account);
        assert_eq!(set["Parameters"].as_array().map(Vec::len), Some(3));
        Ok(())
    }
}
