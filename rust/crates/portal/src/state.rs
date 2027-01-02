//! Who plays, and what this team sees.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::http::{Api, Call, Failure, path};
use tenkacloud_ui::i18n::T;
use tenkacloud_ui::parts::ErrorNotice;
use tenkacloud_ui::session::Token;
use tenkacloud_ui::sign_in::{Door, sign_out};
use tenkacloud_ui::time::now;

use crate::config::Config;
use crate::model::{Entry, Gate, Leaderboard, News, NewsItem, Problem, TeamView};
use crate::play::as_own_run;

const SESSION: &str = "TenkaCloud.participant.portalSession";
/// Until 2026 the key of the team itself was kept here.
const OLD_SESSION: &str = "TenkaCloud.participant.session";
/// The page leaves a little earlier than the server stops listening.
const MARGIN: i64 = 5_000;
const IDLE: i64 = 6 * 60 * 60 * 1000;
const REFRESH: u64 = 30_000;
/// The same for a run of one's own, whose host has nobody else to answer.
const OWN_REFRESH: u64 = 10_000;
const NEWS: u64 = 60_000;
/// The same while everybody waits for the start, which the organizers can give at any time.
const NEWS_BEFORE: u64 = 20_000;

/// Somebody who plays for a team.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub token: Token,
    pub team_id: String,
    pub team_name: String,
    /// The team chose its own name already.
    pub named: bool,
    pub event_id: String,
    pub expires_at: i64,
}

/// What stays in the browser. The key of the team is not in it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    session_token: String,
    #[serde(default)]
    team_id: String,
    team_name: String,
    event_id: String,
    expires_at: i64,
    #[serde(default)]
    team_name_set_by_competitor: bool,
}

/// The session that a browser kept, and whether there was one that is over.
fn restore(kept: Option<&str>, now: i64) -> (Option<Session>, bool) {
    let Some(text) = kept else {
        return (None, false);
    };
    let stored = serde_json::from_str::<Stored>(text).ok();
    let session =
        stored.filter(|stored| stored.expires_at > now && !stored.session_token.is_empty());
    let session = session.map(|stored| Session {
        token: Token::Key(stored.session_token),
        team_id: stored.team_id,
        team_name: stored.team_name,
        named: stored.team_name_set_by_competitor,
        event_id: stored.event_id,
        expires_at: stored.expires_at,
    });
    let over = session.is_none();
    (session, over)
}

impl Session {
    fn keep(&self, storage: Kept) {
        // A cookie outlives the page by itself, and the server knows whose it is.
        let Token::Key(token) = &self.token else {
            return;
        };
        let stored = Stored {
            session_token: token.clone(),
            team_id: self.team_id.clone(),
            team_name: self.team_name.clone(),
            event_id: self.event_id.clone(),
            expires_at: self.expires_at,
            team_name_set_by_competitor: self.named,
        };
        if let Ok(text) = serde_json::to_string(&stored) {
            storage.set(SESSION, &text);
        }
    }
}

/// Somebody whom an organization signed in, and the teams this person plays for.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub member_id: String,
    pub expires_at: i64,
    pub teams: Vec<MemberTeam>,
    pub team_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberTeam {
    pub event_name: String,
    pub team_id: String,
    pub team_name: Option<String>,
}

/// Everything the screens share. It lives as long as the page.
#[derive(Clone, Copy)]
pub struct Portal {
    config: StoredValue<Config>,
    pub session: RwSignal<Option<Session>>,
    /// The last session ended by itself.
    pub ended: RwSignal<bool>,
    /// It is known whether somebody is signed in.
    pub ready: RwSignal<bool>,
    pub member: RwSignal<Option<Member>>,
    /// An invitation waits on the sign-in screen.
    pub invited: RwSignal<bool>,

    pub view: RwSignal<Option<TeamView>>,
    pub error: RwSignal<Option<String>>,
    pub board: RwSignal<Option<Leaderboard>>,
    pub board_error: RwSignal<Option<String>>,
    pub news: RwSignal<Option<News>>,
    pub news_error: RwSignal<Option<String>>,
    seen: RwSignal<Option<String>>,
    /// Everybody sees what happens without pressing anything, until somebody switches it off.
    pub follows: RwSignal<bool>,
    pub refreshing: RwSignal<bool>,
    /// Something changed while the answer was on its way.
    stale: StoredValue<bool>,
}

/// Renews what is shown only when there is something new, so nothing flickers.
fn renew<T: PartialEq + Send + Sync + 'static>(signal: RwSignal<T>, value: T) {
    if signal.with_untracked(|shown| *shown != value) {
        signal.set(value);
    }
}

impl Portal {
    pub fn provide(config: Config) -> Self {
        let storage = Kept::for_host(config.in_page);
        let kept = storage.get(SESSION);
        let (session, over) = restore(kept.as_deref(), now());
        let old = storage.get(OLD_SESSION).is_some();
        storage.remove(OLD_SESSION);
        if over {
            storage.remove(SESSION);
        }
        let portal = Self {
            ready: RwSignal::new(!config.organizations || session.is_some()),
            ended: RwSignal::new(over || (old && session.is_none())),
            config: StoredValue::new(config),
            session: RwSignal::new(session),
            member: RwSignal::new(None),
            invited: RwSignal::new(false),
            view: RwSignal::new(None),
            error: RwSignal::new(None),
            board: RwSignal::new(None),
            board_error: RwSignal::new(None),
            news: RwSignal::new(None),
            news_error: RwSignal::new(None),
            seen: RwSignal::new(None),
            follows: RwSignal::new(true),
            refreshing: RwSignal::new(false),
            stale: StoredValue::new(false),
        };
        provide_context(portal);
        portal
    }

    pub fn config(self) -> Config {
        self.config.get_value()
    }

    /// Requests of whoever is signed in.
    pub fn api(self) -> Api {
        let session = self.session.get_untracked();
        let token = session.map_or(Token::Cookie, |session| session.token);
        Api::new(&self.config.with_value(|config| config.base.clone()), token)
    }

    fn api_with(self, token: Token) -> Api {
        Api::new(&self.config.with_value(|config| config.base.clone()), token)
    }

    async fn enter(self, token: Token, expires_at: i64) -> Result<(), Failure> {
        let api = self.api_with(token.clone());
        let view: TeamView = api.send(Call::get("portal/me")).await?;
        let view = as_own_run(self, view);
        let session = Session {
            token,
            team_id: view.team.team_id.clone().unwrap_or_default(),
            team_name: view.team.team_name.clone(),
            named: view.team.team_name_set_by_competitor,
            event_id: view.team.event_id.clone().unwrap_or_default(),
            expires_at,
        };
        session.keep(Kept::for_host(self.config().in_page));
        self.view.set(Some(view));
        self.ended.set(false);
        self.session.set(Some(session));
        Ok(())
    }

    /// Exchanges the key of a team for a session. The key itself is not kept: it stays valid for
    /// the whole event, and a session does not.
    pub async fn sign_in(self, key: &str) -> Result<(), Failure> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Issued {
            token: String,
            expires_at: i64,
        }
        let api = self.api_with(Token::Key(key.to_owned()));
        let issued: Issued = api.send(Call::post("portal/session")).await?;
        self.enter(Token::Key(issued.token), issued.expires_at)
            .await
    }

    /// Finds out whom the cookie of this browser stands for.
    pub async fn resume(self) {
        let api = self.api_with(Token::Cookie);
        if let Ok(member) = api.send::<Member>(Call::get("portal/session")).await {
            let chosen = member.team_id.clone();
            let only = match &*member.teams {
                [only] => Some(only.team_id.clone()),
                _ => None,
            };
            let expires_at = member.expires_at;
            self.member.set(Some(member));
            // Whoever plays for one team only has nothing to choose. When this fails, the choice
            // is offered instead.
            let _ = match (chosen, only) {
                (Some(_), _) => self.enter(Token::Cookie, expires_at).await,
                (None, Some(team)) => self.choose(&team).await,
                (None, None) => Ok(()),
            };
        }
        self.ready.set(true);
    }

    pub async fn choose(self, team: &str) -> Result<(), Failure> {
        let api = self.api_with(Token::Cookie);
        let call = Call::post("portal/session/team").json(json!({ "teamId": team }));
        let _: Value = api.send(call).await?;
        let member = self.member.get_untracked();
        let expires_at = member.map_or(0, |member| member.expires_at);
        self.enter(Token::Cookie, expires_at).await
    }

    /// Whether this person plays for another team too.
    pub fn has_teams(self) -> bool {
        let several = |member: &Member| member.teams.len() > 1;
        self.member
            .with(|member| member.as_ref().is_some_and(several))
    }

    fn forget(self) {
        self.session.set(None);
        self.view.set(None);
        self.error.set(None);
        self.board.set(None);
        self.board_error.set(None);
        self.news.set(None);
        self.news_error.set(None);
        self.follows.set(true);
    }

    /// Goes back to the choice of teams.
    pub fn leave_team(self) {
        self.forget();
    }

    /// The server does not accept the session any more.
    pub fn end(self) {
        self.close(true);
    }

    pub fn leave(self) {
        self.close(false);
    }

    fn close(self, ended: bool) {
        let api = self.api();
        let is_member = self.member.get_untracked().is_some();
        spawn_local(async move {
            // The exercise pages of other teams stay open until this is known.
            let call = Call::post("portal/me/public-web/logout").outlive_page();
            let _ = api.send::<Value>(call).await;
            // The cookie goes last, because it proves whose access ends.
            if is_member && !ended {
                let left = sign_out(&api.base, Door::Portal).await;
                browser::open_here(match left {
                    Ok(()) => "/login",
                    Err(_) => "/login?sign-in=sign_out_failed",
                });
            }
        });
        let storage = Kept::for_host(self.config().in_page);
        // A different tab may already have signed in to another team.
        if let Some(raw) = storage.get(SESSION)
            && let Ok(saved) = serde_json::from_str::<Stored>(&raw)
            && self.session.with_untracked(|current| {
                current.as_ref().is_some_and(
                    |s| matches!(&s.token,Token::Key(token) if token == &saved.session_token),
                )
            })
        {
            storage.remove(SESSION);
        }
        self.forget();
        self.member.set(None);
        self.ended.set(ended);
    }

    /// Takes the answer, or ends the session that was refused.
    pub fn check<T>(self, answer: Result<T, Failure>) -> Result<T, Failure> {
        if answer.as_ref().is_err_and(Failure::signed_out) {
            self.end();
        }
        answer
    }

    pub async fn rename(self, name: &str) -> Result<(), Failure> {
        let call = Call::patch("portal/me").json(json!({ "teamName": name }));
        let view: TeamView = self.check(self.api().send(call).await)?;
        let view = as_own_run(self, view);
        self.session.update(|session| {
            if let Some(session) = session {
                session.team_name = view.team.team_name.clone();
                session.named = view.team.team_name_set_by_competitor;
                session.keep(Kept::for_host(self.config().in_page));
            }
        });
        renew(self.view, Some(view));
        Ok(())
    }

    /// Asks for the state of the team and the ranking.
    pub fn refresh(self) {
        if self.refreshing.get_untracked() {
            self.stale.set_value(true);
            return;
        }
        let Some(session) = self.session.get_untracked() else {
            return;
        };
        self.refreshing.set(true);
        spawn_local(async move {
            loop {
                self.stale.set_value(false);
                self.read(&session).await;
                if !self.stale.get_value() {
                    break;
                }
            }
            self.refreshing.set(false);
        });
    }

    /// Whether the answer still belongs to whoever is signed in. The cookie of a member stays the
    /// same when this person goes on with another team.
    fn is_for(self, session: &Session) -> bool {
        let same = |current: &Session| {
            (&current.token, &current.team_id) == (&session.token, &session.team_id)
        };
        self.session
            .with_untracked(|current| current.as_ref().is_some_and(same))
    }

    async fn read(self, session: &Session) {
        let api = self.api_with(session.token.clone());
        let view = api.send::<TeamView>(Call::get("portal/me")).await;
        if !self.is_for(session) {
            return;
        }
        match self.check(view) {
            Ok(view) => {
                let view = as_own_run(self, view);
                if view.local_play
                    && view.local_play_finished
                    && self.view.with_untracked(Option::is_none)
                {
                    // A fresh tab restored a finished personal run, never a competition login.
                    self.leave();
                    return;
                }
                renew(self.view, Some(view));
                renew(self.error, None);
            }
            Err(failure) if failure.signed_out() => return,
            Err(failure) => renew(self.error, Some(failure.to_string())),
        }
        let board = api
            .send::<Leaderboard>(Call::get("portal/leaderboard"))
            .await;
        if !self.is_for(session) {
            return;
        }
        match board {
            Ok(board) => {
                renew(self.board, Some(board));
                renew(self.board_error, None);
            }
            Err(failure) => renew(self.board_error, Some(failure.to_string())),
        }
    }

    /// The same after something changed. Points can take a while to arrive, so it asks again
    /// a few times.
    pub fn refresh_soon(self) {
        self.refresh();
        for wait in [1_000, 5_000, 35_000, 65_000] {
            set_timeout(
                move || self.refresh(),
                std::time::Duration::from_millis(wait),
            );
        }
    }

    fn read_news(self) {
        let Some(session) = self.session.get_untracked() else {
            return;
        };
        spawn_local(async move {
            let api = self.api_with(session.token.clone());
            let news = api.send::<News>(Call::get("portal/me/notifications")).await;
            if !self.is_for(&session) {
                return;
            }
            match self.check(news) {
                Ok(news) => {
                    let is_other = self.news.with_untracked(|before| {
                        let before = before.as_ref();
                        before.is_some_and(|before| news.is_other_than(before))
                    });
                    if is_other {
                        self.refresh();
                    }
                    renew(self.news, Some(news));
                    renew(self.news_error, None);
                    // Another tab may have shown them already.
                    renew(self.seen, Kept::Always.get(&seen_key(&session.event_id)));
                }
                Err(failure) => renew(self.news_error, Some(failure.to_string())),
            }
        });
    }

    /// Everything up to this moment was shown.
    pub fn mark_seen(self, moment: &str) {
        let Some(session) = self.session.get_untracked() else {
            return;
        };
        let seen = self.seen.get_untracked();
        if seen.is_none_or(|seen| *seen < *moment) {
            Kept::Always.set(&seen_key(&session.event_id), moment);
            self.seen.set(Some(moment.to_owned()));
        }
    }

    pub fn unread(self) -> usize {
        let seen = self.seen.get();
        self.news.with(|news| {
            let items = news.as_ref().map_or(&[][..], |news| &news.items);
            unread(items, seen.as_deref())
        })
    }

    /// Keeps everything current while the part of the screen that calls it is shown.
    pub fn follow(self) {
        Effect::new(move || {
            let session = self.session.read();
            let Some(session) = session.as_ref() else {
                return;
            };
            self.seen
                .set(Kept::Always.get(&seen_key(&session.event_id)));
            let left = session.expires_at - now() - MARGIN;
            browser::after(left, move || self.end());
        });
        Effect::new(move || {
            self.refresh();
            self.read_news();
        });
        let waits = Memo::new(move |_| {
            let gate = |view: &TeamView| view.event_gate.clone();
            let gate = self.view.with(|view| view.as_ref().and_then(gate));
            matches!(gate, Some(Gate::ScoringNotStarted { .. }))
        });
        Effect::new(move || {
            let every = if waits.get() { NEWS_BEFORE } else { NEWS };
            browser::every(every, move || self.read_news());
        });
        let own = Memo::new(move |_| {
            self.view
                .with(|view| view.as_ref().is_some_and(|view| view.local_play))
        });
        Effect::new(move || {
            // A run of one's own has no switch for it.
            let every = match own.get() {
                true => Some(OWN_REFRESH),
                false => self.follows.get().then_some(REFRESH),
            };
            if let Some(every) = every {
                browser::every(every, move || {
                    if !self.is_over() {
                        self.refresh();
                    }
                });
            }
        });
        Effect::new(move || tenkacloud_ui::session::leave_when_idle(IDLE, move || self.leave()));
    }

    /// Nothing can change any more: every environment failed or is gone.
    fn is_over(self) -> bool {
        use crate::model::Deployment::{Deleted, Failed};
        self.view.with_untracked(|view| {
            let over = |problem: &Problem| [Failed, Deleted].contains(&problem.status);
            view.as_ref()
                .is_some_and(|view| view.local_play_finished || view.problems.iter().all(over))
        })
    }

    /// Why nobody gets into the environments at the moment.
    pub fn closed(self) -> Option<&'static str> {
        self.view
            .with(|view| view.as_ref()?.event_gate.as_ref()?.closed())
    }

    /// Nothing is scored any more, and everything stays there to read.
    pub fn over(self) -> bool {
        self.view.with(|view| {
            let gate = view.as_ref().and_then(|view| view.event_gate.as_ref());
            gate == Some(&crate::model::Gate::ScoringEnded)
        })
    }

    /// What the catalog says about a problem.
    pub fn problem(self, job: &str) -> Option<Problem> {
        self.view.with(|view| {
            let mut problems = view.as_ref()?.problems.iter();
            problems.find(|problem| problem.job_id == job).cloned()
        })
    }

    pub fn entry(self, problem: &str) -> Option<Entry> {
        self.view.with(|view| {
            let entries = &view.as_ref()?.problem_catalog;
            entries.iter().find(|entry| entry.id == problem).cloned()
        })
    }

    /// Whether this event has anything in AWS for whoever is signed in.
    pub fn offers_aws(self) -> bool {
        let any = self.view.with(|view| {
            let problems = view.as_ref().map_or(&[][..], |view| &view.problems);
            problems.is_empty() || problems.iter().any(Problem::in_cloud)
        });
        any && !self.read_only() && self.config.with_value(|config| config.has_aws)
    }

    pub fn read_only(self) -> bool {
        self.view.with(|view| {
            let division = view.as_ref().and_then(|view| view.division.as_ref());
            division.is_some_and(|division| division.read_only)
        })
    }
}

fn seen_key(event: &str) -> String {
    format!("TenkaCloud.participant.lastSeenNotificationAt:{event}")
}

fn unread(items: &[NewsItem], seen: Option<&str>) -> usize {
    let is_new = |item: &&NewsItem| seen.is_none_or(|seen| *item.occurred_at > *seen);
    items.iter().filter(is_new).count()
}

/// Says that what is on the screen may be old.
pub fn trouble(portal: Portal, t: T) -> impl IntoView {
    move || {
        portal.error.get().map(|error| {
            let hint = if portal
                .view
                .with(|view| view.as_ref().is_some_and(|v| v.local_play))
            {
                t.text("play.retry_notice")
            } else {
                error
            };
            view! { <ErrorNotice title=t.text("app.fetch_status_failed") hint=hint /> }
        })
    }
}

pub fn use_portal() -> Portal {
    expect_context()
}

/// `portal/me/problems/<problem>/<action>`.
pub fn about(problem: &str, action: &str) -> String {
    format!("{}/{action}", path(["portal", "me", "problems", problem]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(expires_at: i64) -> String {
        json!({
            "sessionToken": "t", "teamId": "team-1", "teamName": "A", "eventId": "e1",
            "issuedAt": 1, "expiresAt": expires_at, "teamNameSetByCompetitor": true,
        })
        .to_string()
    }

    #[test]
    fn restores_a_session_until_it_ends() {
        let (session, over) = restore(Some(&kept(100)), 50);
        let session = session.expect("session");
        assert_eq!((session.token, over), (Token::Key("t".into()), false));
        assert!(session.named);
        assert_eq!(restore(Some(&kept(100)), 100), (None, true));
        assert_eq!(restore(Some("{"), 50), (None, true));
        assert_eq!(restore(None, 50), (None, false));
    }

    #[test]
    fn an_answer_for_another_team_of_the_same_person_is_dropped() {
        crate::testing::screen(json!({}), |shown| {
            let mine = shown.portal.session.get_untracked().expect("session");
            let with = |change: fn(&mut Session)| {
                let mut session = mine.clone();
                change(&mut session);
                shown.portal.is_for(&session)
            };
            assert!(with(|session| session.team_name = "New name".into()));
            assert!(!with(|session| session.team_id = "b".into()));
            assert!(!with(|session| session.token = Token::Cookie));
        });
    }

    #[test]
    fn counts_what_nobody_has_seen() {
        let item = |at: &str| NewsItem {
            notification_id: at.into(),
            title: String::new(),
            body: String::new(),
            severity: "info".into(),
            occurred_at: at.into(),
        };
        let items = [item("2026-01-02"), item("2026-01-01")];
        assert_eq!(unread(&items, None), 2);
        assert_eq!(unread(&items, Some("2026-01-01")), 1);
        assert_eq!(unread(&items, Some("2026-01-02")), 0);
    }
}
