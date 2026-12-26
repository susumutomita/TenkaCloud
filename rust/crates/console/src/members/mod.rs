//! Who organizes, how everybody signs in, and what was done.

mod history;
mod identity;
mod invited;
mod people;

use leptos::prelude::*;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Notice, Tabs, Title};

use self::history::History;
use self::identity::Identity;
use self::invited::Invited;
use self::people::People;
use crate::state::use_console;

/// What an organizer can be, with the fewest permissions last.
const ROLES: [&str; 3] = ["Admin", "Operator", "Viewer"];

#[component]
pub fn MembersPage() -> impl IntoView {
    let t = use_t();
    let owner = use_console().is_owner();
    let chosen = RwSignal::new("members");
    let tabs = move || {
        let tab = |name: &'static str| (name, t.text(&format!("members.tab_{name}")));
        ["members", "invitations", "identity", "history"]
            .map(tab)
            .to_vec()
    };
    let shown = move || match chosen.get() {
        "members" => view! { <People /> }.into_any(),
        "invitations" => view! { <Invited /> }.into_any(),
        "identity" => view! { <Identity /> }.into_any(),
        _ => view! { <History /> }.into_any(),
    };
    view! {
        <Title text=t.at("members.title") about=t.at("members.description") />
        {if owner {
            view! {
                <Tabs
                    label=t.at("members.title")
                    tabs=Signal::derive(tabs)
                    chosen=chosen
                    choose=move |tab| chosen.set(tab)
                    shown=shown
                />
            }
                .into_any()
        } else {
            view! { <Notice>{t.at("members.owners_only")}</Notice> }.into_any()
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn only_owners_manage_the_members() {
        screen(|shown| {
            let page = || view! { <MembersPage /> }.to_html();
            assert!(page().contains("サインイン方法"));
            let session = shown.console.session;
            session.update(|session| session.as_mut().expect("a session").is_owner = false);
            assert!(!page().contains("サインイン方法</button>") && page().contains("オーナーだけ"));
        });
    }
}
