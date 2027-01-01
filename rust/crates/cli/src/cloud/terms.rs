//! What the operator chose for a shared service, wherever it runs.

use std::future::ready;
use std::rc::Rc;

use serde_json::{Value, json};
use tenkacloud_cloud::{AmazonSettings, Credentials, CredentialsProvider, PlatformRole};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::front::Role;
use tenkacloud_core::practice::{PRACTICE, Practice};
use tenkacloud_https::http::{DirectTransport, ProxiedTransport};
use tenkacloud_replica::{Remote, clouds_in_use, create_organization, note, stacks_in_use};
use tenkacloud_worker::Catalog;

use super::problems::{Asked, Reach};
use super::set;
use crate::options::Arguments;
use crate::platform::LocalPlatform;

/// The option, unless it is empty.
pub fn given<'a>(options: &'a Arguments, name: &str) -> Option<&'a str> {
    options.value(name).filter(|value| !value.is_empty())
}

/// As whom the service assumes the roles of the competitors' accounts.
enum Operator {
    /// The user that the template of `aws-operator` creates.
    User {
        access_key_id: String,
        secret_access_key: String,
    },
    /// A role that the platform gives to the running service.
    Role(PlatformRole),
    /// The role of this function on AWS Lambda.
    Function(Credentials),
}

/// The operator's AWS account, and as whom the service hosts exercises.
pub struct Aws {
    account: String,
    region: String,
    operator: Operator,
    /// Where the service's deployment put the templates for the competitors' accounts.
    templates: Option<String>,
}

impl Aws {
    /// With the key of the operator's user.
    pub fn with_key(
        account: &str,
        region: &str,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let Some(operator) = key(environment) else {
            fail!(
                "Set TENKACLOUD_AWS_ACCESS_KEY_ID and TENKACLOUD_AWS_SECRET_ACCESS_KEY to a key of the user that the template of \"tenkacloud cloud aws-operator\" creates."
            );
        };
        Ok(Self {
            account: account.to_owned(),
            region: region.to_owned(),
            operator,
            templates: None,
        })
    }

    /// The owners of accounts create their role with a click, from the templates at this address.
    pub fn with_templates(self, templates: Option<&str>) -> Self {
        let templates = templates.map(str::to_owned);
        Self { templates, ..self }
    }

    /// With the key, or else as the role that the platform gives to this process.
    pub fn of_this_process(
        account: &str,
        region: &str,
        role: Option<&str>,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        if let (None, None, Some(function)) =
            (key(&environment), role, of_the_function(&environment))
        {
            return Ok(Self {
                account: account.to_owned(),
                region: region.to_owned(),
                operator: Operator::Function(function),
                templates: None,
            });
        }
        // Set by Amazon ECS in the containers of a task that has a role.
        let task = environment("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI");
        let task = task.filter(|path| path.starts_with('/'));
        let own = format!("arn:aws:iam::{account}:role/");
        let operator = match (key(environment), role, task) {
            (Some(_), Some(_), _) => {
                fail!("Give the service either a key of the operator's user or --aws-role.")
            }
            (Some(user), None, _) => user,
            (None, Some(role), _) if !role.starts_with(&own) => {
                fail!("--aws-role is a role of the operator's own account: {own}<name>.")
            }
            (None, Some(role), _) => Operator::Role(PlatformRole::Google {
                role_arn: role.to_owned(),
                region: region.to_owned(),
            }),
            (None, None, Some(path)) => Operator::Role(PlatformRole::Container(path)),
            (None, None, None) => fail!(
                "Nothing says as whom this process enters AWS. Run it on Amazon ECS with a task role, name --aws-role on Google Cloud, or set TENKACLOUD_AWS_ACCESS_KEY_ID and TENKACLOUD_AWS_SECRET_ACCESS_KEY to a key of the user that the template of \"tenkacloud cloud aws-operator\" creates."
            ),
        };
        Ok(Self {
            account: account.to_owned(),
            region: region.to_owned(),
            operator,
            templates: None,
        })
    }

    pub fn secret(&self) -> Option<&str> {
        match &self.operator {
            Operator::User {
                secret_access_key, ..
            } => Some(secret_access_key),
            Operator::Role(_) | Operator::Function(_) => None,
        }
    }

    /// Issues the credentials of the role, if it is one.
    pub fn role(&self) -> Option<CredentialsProvider> {
        match &self.operator {
            Operator::User { .. } => None,
            Operator::Role(role) => {
                let direct = Rc::new(DirectTransport::new());
                Some(role.clone().provider(direct, Rc::new(ProxiedTransport)))
            }
            Operator::Function(credentials) => {
                let credentials = credentials.clone();
                Some(Rc::new(move || Box::pin(ready(Ok(credentials.clone())))))
            }
        }
    }

    /// What the service is told in the open. The secret is a binding of its own.
    fn deployment(&self) -> Value {
        let mut told = json!({ "accountId": self.account, "region": self.region });
        if let Operator::User { access_key_id, .. } = &self.operator {
            told["accessKeyId"] = json!(access_key_id);
        }
        if let Some(templates) = &self.templates {
            told["templates"] = json!(templates);
        }
        told
    }

    /// The operator's account that the teams' accounts let in now, if it is another one.
    pub fn replaces<'a>(&self, deployed: &'a Value) -> Option<&'a str> {
        let account = deployed["aws"]["accountId"].as_str();
        account.filter(|account| *account != self.account)
    }

    pub async fn check(&self) -> Result<()> {
        let Self {
            account, region, ..
        } = self;
        let settings = match (&self.operator, self.role()) {
            (
                Operator::User {
                    access_key_id,
                    secret_access_key,
                },
                _,
            ) => AmazonSettings::new(account, region, access_key_id, secret_access_key)?,
            (_, Some(role)) => AmazonSettings::with_role(account, region, role)?,
            (_, None) => fail!("The role has no credentials."),
        };
        let (transport, platform) = (Rc::new(ProxiedTransport), Rc::new(LocalPlatform));
        settings.check(transport, platform).await
    }
}

/// What AWS Lambda gives to a function for its role. The platform stops a process before that
/// expires.
pub fn of_the_function(environment: impl Fn(&str) -> Option<String>) -> Option<Credentials> {
    let set = |name| set(&environment, name);
    // Everywhere else these variables hold a key of whoever started this, which may do far more.
    set(super::lambda::RUNTIME)?;
    Some(Credentials {
        access_key_id: set("AWS_ACCESS_KEY_ID")?,
        secret_access_key: set("AWS_SECRET_ACCESS_KEY")?,
        session_token: Some(set("AWS_SESSION_TOKEN")?),
        expiration: None,
    })
}

fn key(environment: impl Fn(&str) -> Option<String>) -> Option<Operator> {
    let set = |name| set(&environment, name);
    // Not the names that the operator's other tools read, whose key may do far more.
    Some(Operator::User {
        access_key_id: set("TENKACLOUD_AWS_ACCESS_KEY_ID")?,
        secret_access_key: set("TENKACLOUD_AWS_SECRET_ACCESS_KEY")?,
    })
}

/// Who is let in at all, before anybody signs in to an organization.
#[derive(Default)]
pub struct Protection {
    /// Keys open nothing, in any organization.
    pub identity_required: bool,
    /// The team of Cloudflare Access, and the audience tag of its application for each role.
    pub access: Option<(String, Vec<(Role, String)>)>,
}

impl Protection {
    fn new(options: &Arguments) -> Result<Self> {
        let given = |name| given(options, name);
        let audiences = [
            (Role::Admin, given("access-admin")),
            (Role::Participant, given("access-participant")),
        ];
        let audiences = audiences.into_iter();
        let audiences: Vec<_> = audiences
            .filter_map(|(role, audience)| Some((role, audience?.to_owned())))
            .collect();
        let access = match (given("access-team"), audiences.is_empty()) {
            (Some(team), false) => Some((team.to_owned(), audiences)),
            (None, true) => None,
            _ => fail!(
                "Name --access-team, and with --access-admin or --access-participant the audience tag of the Access application in front of that address."
            ),
        };
        Ok(Self {
            identity_required: options.flag("require-identity"),
            access,
        })
    }

    fn audience(&self, role: Role) -> Option<(&str, &str)> {
        let (team, audiences) = self.access.as_ref()?;
        let mut of_role = audiences.iter().filter(|(guarded, _)| *guarded == role);
        of_role.next().map(|(_, tag)| (team.as_str(), tag.as_str()))
    }

    fn describe(&self, role: Role, deployment: &mut Value) {
        if self.identity_required {
            deployment["identityRequired"] = json!(true);
        }
        if let Some((team, audience)) = self.audience(role) {
            deployment["access"] = json!({ "team": team, "audience": audience });
        }
    }

    /// Whether the service lets somebody in with these settings whom it refuses now.
    pub fn is_less_than(&self, role: Role, deployed: &Value) -> bool {
        deployed["identityRequired"] == true && !self.identity_required
            || !deployed["access"].is_null() && self.audience(role).is_none()
    }
}

/// What is the same wherever the service runs.
pub struct Terms<'a> {
    pub aws: Option<Aws>,
    /// Whether teams may also bring their own connections to other clouds.
    pub other_clouds: bool,
    pub problems: Asked<'a>,
    pub protection: Protection,
    pub practice: Option<Practice>,
}

impl<'a> Terms<'a> {
    /// `aws` finds out as whom the service enters AWS, given the account and the region.
    pub fn new(
        options: &'a Arguments,
        aws: impl FnOnce(&str, &str) -> Result<Aws>,
    ) -> Result<Self> {
        let given = |name| given(options, name);
        let aws = match (given("aws-account"), given("aws-region")) {
            (Some(account), Some(region)) => Some(aws(account, region)?),
            (None, None) => None,
            _ => fail!("Name both --aws-account and --aws-region."),
        };
        Ok(Self {
            aws,
            other_clouds: options.flag("other-clouds"),
            problems: Asked::new(options)?,
            protection: Protection::new(options)?,
            practice: practice(
                given("practice-battle"),
                given("practice-seats"),
                given("practice-minutes"),
            )?,
        })
    }

    /// What the service can enter, which `itself` is in AWS or has something that stands in for it.
    pub fn reach(&self, itself: bool) -> Reach {
        Reach {
            amazon: self.aws.is_some() || itself,
            other_clouds: self.other_clouds,
        }
    }

    /// Fails while exercises run that nobody could tear down any more. A Simulator may stand in for
    /// AWS.
    pub async fn fit(&self, remote: &dyn Remote, simulated: bool) -> Result<()> {
        if self.aws.is_none() && !simulated && stacks_in_use(remote).await? {
            fail!(
                "Exercises of this service still run in AWS accounts. Name --aws-account and --aws-region again, or tear them down first."
            );
        }
        if !self.other_clouds && clouds_in_use(remote).await? {
            fail!(
                "Exercises of this service still run in other clouds than AWS. Name --other-clouds again, or tear them down first."
            );
        }
        Ok(())
    }

    /// Fails if people are to practice a Battle that the catalog does not have.
    pub fn practiced(&self, catalog: &Catalog) -> Result<()> {
        if let Some(Practice { battle, .. }) = &self.practice {
            let mut battles = catalog.battles.iter();
            if !battles.any(|known| known.problem_id == *battle) {
                fail!("The catalog has no Battle {battle}, which --practice-battle names.");
            }
        }
        Ok(())
    }

    /// Creates the organization of those who practice, if anybody can.
    pub async fn open_practice(&self, remote: &dyn Remote) -> Result<()> {
        if self.practice.is_some() && create_organization(remote, PRACTICE).await? {
            note(remote, PRACTICE, "created").await?;
        }
        Ok(())
    }

    /// What one of the two applications is told, without any secret.
    pub fn deployment(&self, role: Role, admin: &str, participant: &str) -> Value {
        let mut deployment = json!({ "role": role.as_str(), "origin": participant });
        if role == Role::Admin {
            deployment["origin"] = json!(admin);
            deployment["participantOrigin"] = json!(participant);
        }
        if let Some(aws) = &self.aws {
            deployment["aws"] = aws.deployment();
        }
        if self.other_clouds {
            deployment["otherClouds"] = json!(true);
        }
        self.protection.describe(role, &mut deployment);
        if let Some(practice) = &self.practice {
            deployment["practice"] = json!(practice);
        }
        deployment
    }
}

/// What the operator chose for a deployment to Cloudflare Workers.
pub struct Wanted<'a> {
    /// The organizers' address and the participants', unless they are the platform's.
    pub domains: Option<(&'a str, &'a str)>,
    /// Whether this may let somebody in whom the deployed service refuses.
    pub may_drop: bool,
    pub terms: Terms<'a>,
}

impl<'a> Wanted<'a> {
    pub fn new(
        options: &'a Arguments,
        environment: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let domains = (
            given(options, "admin-domain"),
            given(options, "participant-domain"),
        );
        let domains = match domains {
            (Some(admin), Some(participant)) if admin != participant => Some((admin, participant)),
            (None, None) => None,
            _ => fail!("Name two different domains, --admin-domain and --participant-domain."),
        };
        Ok(Self {
            domains,
            may_drop: options.flag("drop-protection"),
            terms: Terms::new(options, |account, region| {
                Aws::with_key(account, region, environment)
            })?,
        })
    }
}

fn practice(
    battle: Option<&str>,
    seats: Option<&str>,
    minutes: Option<&str>,
) -> Result<Option<Practice>> {
    let (battle, seats) = match (battle, seats, minutes) {
        (Some(battle), Some(seats), _) => (battle.to_owned(), seats),
        (None, None, None) => return Ok(None),
        _ => fail!(
            "Say with --practice-battle which Battle people practice, and with --practice-seats how many at a time."
        ),
    };
    let (Ok(seats), Ok(minutes)) = (seats.parse(), minutes.unwrap_or("30").parse()) else {
        fail!("--practice-seats and --practice-minutes are whole numbers.");
    };
    let practice = Practice {
        battle,
        seats,
        minutes,
    };
    practice.check()?;
    Ok(Some(practice))
}

#[cfg(test)]
mod tests {
    use tenkacloud_worker::Deployment;

    use super::*;

    #[test]
    fn the_service_understands_the_aws_account_it_is_given() -> Result<()> {
        let environment = |name: &str| match name {
            "TENKACLOUD_AWS_ACCESS_KEY_ID" => Some("AKIAIOSFODNN7EXAMPLE".to_owned()),
            "TENKACLOUD_AWS_SECRET_ACCESS_KEY" => Some("kept apart".to_owned()),
            _ => None,
        };
        // Another key of the same machine is never taken instead.
        let foreign = |name: &str| name.starts_with("AWS_").then(|| "x".to_owned());
        assert!(Aws::with_key("999999999999", "ap-northeast-1", foreign).is_err());
        let aws = Aws::with_key("999999999999", "ap-northeast-1", environment)?;
        let mut given = aws.deployment();
        assert!(!given.to_string().contains("kept apart"));
        // As `worker.js` completes it.
        given["secretAccessKey"] = json!(aws.secret());
        let deployment = json!({
            "role": "admin", "origin": "https://a.example", "masterKey": "k", "aws": given,
        });
        // Accounts that let in another operator would keep this one out.
        assert_eq!(aws.replaces(&deployment), None);
        assert_eq!(aws.replaces(&json!({ "role": "admin" })), None);
        let former = json!({ "aws": { "accountId": "888888888888" } });
        assert_eq!(aws.replaces(&former), Some("888888888888"));
        serde_json::from_value::<Deployment>(deployment)?;
        Ok(())
    }

    #[test]
    fn practice_is_offered_only_as_the_operator_says() -> Result<()> {
        assert_eq!(practice(None, None, None)?, None);
        let half_an_hour = Practice {
            battle: "duel".into(),
            seats: 20,
            minutes: 30,
        };
        assert_eq!(
            practice(Some("duel"), Some("20"), None)?,
            Some(half_an_hour)
        );
        for (battle, seats) in [(None, None), (Some("duel"), None), (None, Some("20"))] {
            assert!(practice(battle, seats, Some("30")).is_err());
        }
        for (seats, minutes) in [("0", "30"), ("many", "30"), ("20", "1"), ("20", "-5")] {
            assert!(practice(Some("duel"), Some(seats), Some(minutes)).is_err());
        }
        Ok(())
    }

    #[test]
    fn a_process_enters_aws_as_whom_its_platform_made_it() -> Result<()> {
        let role = "arn:aws:iam::999999999999:role/TenkaCloud-Operator";
        let aws = |role: Option<&str>, set: &'static [(&str, &str)]| {
            let environment = move |name: &str| {
                let found = set.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| (*value).to_owned())
            };
            Aws::of_this_process("999999999999", "ap-northeast-1", role, environment)
        };
        const TASK: (&str, &str) = (
            "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
            "/v2/credentials/1",
        );
        const KEY: [(&str, &str); 2] = [
            ("TENKACLOUD_AWS_ACCESS_KEY_ID", "AKIAIOSFODNN7EXAMPLE"),
            ("TENKACLOUD_AWS_SECRET_ACCESS_KEY", "kept apart"),
        ];
        let task = aws(None, &[TASK])?;
        let expected = PlatformRole::Container("/v2/credentials/1".to_owned());
        assert!(matches!(&task.operator, Operator::Role(role) if *role == expected));
        assert!(task.role().is_some() && task.secret().is_none());
        assert_eq!(task.deployment()["accessKeyId"], Value::Null);
        const FUNCTION: [(&str, &str); 4] = [
            ("AWS_LAMBDA_RUNTIME_API", "127.0.0.1:9001"),
            ("AWS_ACCESS_KEY_ID", "ASIAIOSFODNN7EXAMPLE"),
            ("AWS_SECRET_ACCESS_KEY", "kept apart"),
            ("AWS_SESSION_TOKEN", "token"),
        ];
        let function = aws(None, &FUNCTION)?;
        assert!(matches!(&function.operator, Operator::Function(_)));
        assert!(function.role().is_some() && function.secret().is_none());
        // Outside of a function these are the key of whoever is at this machine.
        assert!(aws(None, FUNCTION.split_at(1).1).is_err());
        // The operator's own choice comes before what the platform offers.
        let google = aws(Some(role), &[TASK])?;
        assert!(matches!(
            &google.operator,
            Operator::Role(PlatformRole::Google { role_arn, .. }) if role_arn == role
        ));
        assert_eq!(aws(None, &KEY)?.secret(), Some("kept apart"));
        assert!(aws(Some(role), &KEY).is_err());
        assert!(aws(Some("arn:aws:iam::888888888888:role/Else"), &[]).is_err());
        assert!(aws(None, &[]).is_err());
        assert!(aws(None, &[("AWS_ACCESS_KEY_ID", "AKIAIOSFODNN7EXAMPLE")]).is_err());
        Ok(())
    }
}
