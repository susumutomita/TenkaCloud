//! Competitor account registration and organization setup.
use crate::{
    bail,
    error::Result,
    model::{CompetitorAccount, SimulatorAuthority},
};
pub(crate) fn aws_account(value: &str) -> bool {
    value.len() == 12 && value.bytes().all(|byte| byte.is_ascii_digit())
}
pub(crate) fn role_name(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_+=,.@-".contains(&byte))
}

pub(crate) fn valid_id(account_id: &str) -> Result<()> {
    if !aws_account(account_id) {
        bail!(422, "Use a 12-digit AWS account ID.");
    }
    Ok(())
}

pub(crate) fn hosting(account_id: &str, operator: &str, accepted: bool) -> Result<bool> {
    // What a problem runs there reaches the keys and the data of this service.
    let hosting_account = account_id == operator;
    if hosting_account && !accepted {
        bail!(422, "hosting_account" => "TenkaCloud itself runs in this AWS account. Whoever enters a problem's environment there may read its keys and data. Add this account on its own and accept that, or use a separate account.");
    }
    Ok(hosting_account)
}

pub(crate) fn valid_role(name: &str) -> Result<()> {
    if !role_name(name) {
        bail!(422, "Invalid competitor IAM role name.");
    }
    Ok(())
}

pub(crate) fn available(
    accounts: &[CompetitorAccount],
    account_id: &str,
    binding: Option<&SimulatorAuthority>,
) -> Result<()> {
    let registered = accounts.iter().any(|account| {
        account.aws_account_id == account_id && account.simulator_authority.as_ref() == binding
    });
    if registered {
        bail!(409, "Competitor account is already registered.");
    }
    Ok(())
}

pub(crate) fn pending(accounts: Vec<CompetitorAccount>, role: &str) -> Result<Vec<String>> {
    let accounts = accounts.into_iter().filter(|account| {
        !account.verified
            && !account.hosting_account
            && account.simulator_authority.is_none()
            && account.competitor_role_name == role
    });
    let accounts: Vec<_> = accounts.map(|account| account.aws_account_id).collect();
    if accounts.is_empty() {
        bail!(409, "setup_done" => "Every registered account is connected already.");
    }
    Ok(accounts)
}
