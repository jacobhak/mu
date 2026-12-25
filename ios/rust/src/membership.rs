//! Session membership (Active or Archived) as the host states it: listing, the one action a session offers, and how
//! the live list and the host's rows make the lists on screen.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use mu_base::lifecycle::{
    ActionArgs, ActionReply, LIFECYCLE_WIRE, ListArgs, ListPage, Observation, OperationId, Quiet, Request, RowAction,
    RowState, SESSION_ACTION, SESSION_LIST, Scope, SessionId,
};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

use crate::lifecycle::{AgentStatus, CALL_TIMEOUT, EndedSession, HostLink, Overview, Via};
use crate::{MobileClient, MobileError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SessionGroup {
    NeedsYou,
    Idle,
    Working,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SessionActionKind {
    Archive,
    ArchiveWhenFinished,
    CancelArchive,
    Unarchive,
    /// Accept the agent's offer under its final reply.
    AcceptOffer,
}

/// An action made against one observed state: the host refuses it when the session has moved on.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SessionAction {
    pub kind: SessionActionKind,
    /// Opaque; hand it back to `session_act`.
    pub request: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SessionRow {
    pub id: String,
    pub path: String,
    pub title: String,
    pub cwd: String,
    /// Unix seconds.
    pub modified: i64,
    pub group: SessionGroup,
    /// A process holds the session, so opening it attaches instead of reading the stored copy.
    pub live: bool,
    /// Absent while a request waits, and when the host cannot vouch for the state.
    pub action: Option<SessionAction>,
    pub offer: Option<SessionAction>,
}

/// What a host with lifecycle state says beside the live list.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Membership {
    /// Every Active session, running or not.
    pub active: Vec<SessionRow>,
    /// Archived sessions that still have a live agent, which Active does not list.
    pub live_archived: Vec<SessionRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SessionPage {
    pub rows: Vec<SessionRow>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SessionLookup {
    /// False when the host predates lifecycle state.
    pub supported: bool,
    /// Absent for a session with nothing sent yet.
    pub row: Option<SessionRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SessionOutcome {
    /// Why the host refused; `row` then shows what the session is now.
    pub refusal: Option<String>,
    pub row: Option<SessionRow>,
}

fn action(kind: SessionActionKind, request: &Request) -> SessionAction {
    SessionAction { kind, request: serde_json::to_string(request).unwrap_or_default() }
}

pub(crate) fn convert(row: mu_base::lifecycle::SessionRow) -> SessionRow {
    let state = match &row.observation {
        Observation::Current { row } => Some(row),
        Observation::Unavailable { .. } => None,
    };
    let live = match state {
        Some(RowState::NeedsYou { .. } | RowState::Working { .. }) => true,
        Some(RowState::Idle { holder, .. } | RowState::Archived { holder, .. }) => matches!(holder, Quiet::Warm(_)),
        None => false,
    };
    let offered = state.and_then(|s| match s {
        RowState::Idle { offer: Some(offer), .. } => {
            Some(action(SessionActionKind::AcceptOffer, &Request::Accept { offer: offer.clone() }))
        }
        _ => None,
    });
    let act = state.and_then(RowState::action).map(|a| match a {
        RowAction::Archive(r) => action(SessionActionKind::Archive, &r),
        RowAction::ArchiveWhenFinished(r) => action(SessionActionKind::ArchiveWhenFinished, &r),
        RowAction::CancelArchive(r) => action(SessionActionKind::CancelArchive, &r),
        RowAction::Unarchive(r) => action(SessionActionKind::Unarchive, &r),
    });
    SessionRow {
        id: row.id.0,
        path: row.path.to_string_lossy().into_owned(),
        title: row.title,
        cwd: row.cwd,
        modified: row.modified,
        group: match row.group {
            mu_base::lifecycle::Group::NeedsYou => SessionGroup::NeedsYou,
            mu_base::lifecycle::Group::Idle => SessionGroup::Idle,
            mu_base::lifecycle::Group::Working => SessionGroup::Working,
            mu_base::lifecycle::Group::Archived => SessionGroup::Archived,
        },
        live,
        action: act,
        offer: offered,
    }
}

async fn page<S: AsyncRead + AsyncWrite + Unpin>(
    link: &mut HostLink<S>,
    scope: Scope,
    query: &str,
    cursor: Option<String>,
) -> Result<SessionPage> {
    let args = serde_json::to_value(ListArgs { scope, query: query.to_owned(), cursor })?;
    let reply: ListPage =
        serde_json::from_value(link.call(SESSION_LIST, args).await?).context("unreadable session list")?;
    Ok(SessionPage { rows: reply.rows.into_iter().map(convert).collect(), next_cursor: reply.next_cursor })
}

async fn row_of<S: AsyncRead + AsyncWrite + Unpin>(link: &mut HostLink<S>, id: &str) -> Result<Option<SessionRow>> {
    Ok(page(link, Scope::All, id, None).await?.rows.into_iter().find(|r| r.id == id))
}

async fn membership_over<S: AsyncRead + AsyncWrite + Unpin>(
    link: &mut HostLink<S>,
    live: &[String],
) -> Result<Membership> {
    let mut active = Vec::new();
    let mut cursor = None;
    let mut cursors = HashSet::new();
    let mut listed = HashSet::new();
    loop {
        let next = page(link, Scope::Active, "", cursor).await?;
        active.extend(next.rows.into_iter().filter(|row| listed.insert(row.id.clone())));
        let Some(token) = next.next_cursor else { break };
        anyhow::ensure!(cursors.insert(token.clone()), "host repeated a session page");
        cursor = Some(token);
    }
    let absent: Vec<_> = live.iter().filter(|id| !listed.contains(id.as_str())).collect();
    let mut live_archived = Vec::new();
    for id in absent {
        if let Some(row) = row_of(link, id).await?.filter(|r| r.group == SessionGroup::Archived) {
            live_archived.push(row);
        }
    }
    Ok(Membership { active, live_archived })
}

impl MobileClient {
    /// Runs `work` on one host stream; `None` when the host predates lifecycle state.
    fn lifecycle<T>(
        &self,
        what: &'static str,
        work: impl AsyncFnOnce(&mut HostLink<crate::ssh::AttachStream>) -> Result<T>,
    ) -> Result<Option<T>, MobileError> {
        let host = self.host()?;
        if host.predates_lifecycle.load(Ordering::Relaxed) {
            return Ok(None);
        }
        self.block(async {
            timeout(CALL_TIMEOUT, async {
                let command = crate::ssh::host_command(&host.profile, None)?;
                let stream = host.connection.stream(command, None).await?;
                let mut link = HostLink::open(stream, Via::Host).await?;
                host.predates_lifecycle.store(link.wire < LIFECYCLE_WIRE, Ordering::Relaxed);
                let out = if link.wire >= LIFECYCLE_WIRE { Some(work(&mut link).await) } else { None };
                link.close().await;
                out.transpose()
            })
            .await
            .with_context(|| format!("{what} timed out"))?
        })
    }
}

#[uniffi::export]
impl MobileClient {
    /// `None` means the host predates lifecycle state: keep the live and recent lists as they are. `live` are the
    /// ids of the listed agents.
    pub fn session_membership(&self, live: Vec<String>) -> Result<Option<Membership>, MobileError> {
        self.lifecycle("reading sessions", async move |link| membership_over(link, &live).await)
    }

    /// One page of archived sessions, newest first; `None` as for `session_membership`.
    pub fn archived_sessions(&self, cursor: Option<String>) -> Result<Option<SessionPage>, MobileError> {
        self.lifecycle("reading the archive", async move |link| page(link, Scope::Archived, "", cursor).await)
    }

    pub fn session_row(&self, id: String) -> Result<SessionLookup, MobileError> {
        let found = self.lifecycle("reading the session", async move |link| row_of(link, &id).await)?;
        Ok(match found {
            Some(row) => SessionLookup { supported: true, row },
            None => SessionLookup { supported: false, row: None },
        })
    }

    /// Carries out an action taken from a `SessionRow`; never starts an agent.
    pub fn session_act(&self, id: String, request: String) -> Result<SessionOutcome, MobileError> {
        let request: Request = serde_json::from_str(&request).map_err(crate::failed)?;
        let args =
            ActionArgs { session: SessionId(id), operation: OperationId(uuid::Uuid::new_v4().to_string()), request };
        let args: Value = serde_json::to_value(args).map_err(crate::failed)?;
        let reply = self.lifecycle("changing the session", async move |link| {
            serde_json::from_value::<ActionReply>(link.call(SESSION_ACTION, args).await?)
                .context("unreadable session action reply")
        })?;
        Ok(match reply.ok_or_else(|| crate::failed("Update mu on the host to archive sessions"))? {
            ActionReply::Done { row } => SessionOutcome { refusal: None, row: Some(convert(row)) },
            ActionReply::Refused { refusal, row } => {
                SessionOutcome { refusal: Some(refusal.to_string()), row: row.map(convert) }
            }
        })
    }
}

fn dormant(row: &SessionRow, known: &[AgentStatus]) -> AgentStatus {
    let before = known.iter().find(|a| a.id == row.id);
    AgentStatus {
        id: row.id.clone(),
        title: row.title.clone(),
        cwd: row.cwd.clone(),
        started: 0,
        modified: row.modified,
        state: "idle".into(),
        controller: String::new(),
        actions: Vec::new(),
        // The host's row carries none: keep those the agent reported while it ran.
        pr_links: before.map(|a| a.pr_links.clone()).unwrap_or_default(),
    }
}

/// The lists on screen: `agents` are the live ones that are not archived followed by the Active sessions no agent
/// runs, `ended` the Archived ones (live and dormant), newest first. `known` are agents listed before.
#[uniffi::export]
pub fn listed_sessions(
    overview: Overview,
    members: Membership,
    archived: Vec<SessionRow>,
    known: Vec<AgentStatus>,
) -> Overview {
    let filed: HashSet<&str> = members.live_archived.iter().chain(&archived).map(|r| r.id.as_str()).collect();
    let active: HashSet<&str> = members.active.iter().map(|r| r.id.as_str()).collect();
    let live: HashSet<&str> = overview.agents.iter().map(|a| a.id.as_str()).collect();
    // An Active row is newer news than an archive page read before it.
    let mut agents: Vec<_> = overview
        .agents
        .iter()
        .filter(|a| active.contains(a.id.as_str()) || !filed.contains(a.id.as_str()))
        .cloned()
        .collect();
    agents.extend(members.active.iter().filter(|r| !live.contains(r.id.as_str())).map(|r| dormant(r, &known)));
    let mut seen = HashSet::new();
    let mut ended: Vec<_> = members
        .live_archived
        .iter()
        .chain(&archived)
        .filter(|r| !active.contains(r.id.as_str()) && seen.insert(r.id.as_str()))
        .collect();
    ended.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.id.cmp(&b.id)));
    let ended = ended
        .into_iter()
        .map(|r| EndedSession {
            path: r.path.clone(),
            id: r.id.clone(),
            title: r.title.clone(),
            cwd: r.cwd.clone(),
            modified: r.modified,
        })
        .collect();
    Overview { agents, ended, warnings: overview.warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::lifecycle::{ArchiveToken, Group, Revision, WorkToken};
    use mu_base::wire::{AgentLine, ClientLine, MIN_WIRE, WIRE, to_line};
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};

    fn request_of(action: &SessionAction) -> Value {
        serde_json::from_str(&action.request).unwrap()
    }

    fn host_row(id: &str, state: RowState, modified: i64) -> mu_base::lifecycle::SessionRow {
        mu_base::lifecycle::SessionRow {
            id: id.into(),
            path: format!("/s/t_{id}.jsonl").into(),
            title: format!("title {id}"),
            cwd: "/w".into(),
            modified,
            group: state.group(),
            observation: Observation::Current { row: state },
        }
    }

    fn idle(offer: bool) -> RowState {
        RowState::Idle {
            revision: Revision(3),
            holder: Quiet::Dormant,
            offer: offer.then(|| mu_base::lifecycle::OfferToken { revision: Revision(3), reply: "r".into() }),
        }
    }

    fn archived() -> RowState {
        RowState::Archived { holder: Quiet::Warm("rt".into()), archive: ArchiveToken(Revision(4)) }
    }

    #[test]
    fn a_row_offers_the_action_its_state_allows_and_none_while_it_needs_you() {
        let row = convert(host_row("a", idle(true), 1));
        assert_eq!((row.group, row.live), (SessionGroup::Idle, false));
        assert_eq!(row.action.as_ref().map(|a| a.kind), Some(SessionActionKind::Archive));
        assert_eq!(request_of(row.action.as_ref().unwrap()), json!({"op": "archive_now", "revision": 3}));
        assert_eq!(request_of(row.offer.as_ref().unwrap())["op"], "accept");

        let work = WorkToken { revision: Revision(3), runtime: "rt".into(), work: "w".into() };
        let working = convert(host_row("a", RowState::Working { work, pending: None }, 1));
        assert_eq!(working.action.unwrap().kind, SessionActionKind::ArchiveWhenFinished);
        assert!(working.live);

        let needs = RowState::NeedsYou { runtime: "rt".into(), request: "q".into() };
        let needs = convert(host_row("a", needs, 1));
        assert_eq!((needs.group, needs.action, needs.offer), (SessionGroup::NeedsYou, None, None));

        let filed = convert(host_row("a", archived(), 1));
        assert_eq!((filed.action.unwrap().kind, filed.live), (SessionActionKind::Unarchive, true));

        let mut unknown = host_row("a", idle(false), 1);
        unknown.observation = Observation::Unavailable { reason: mu_base::lifecycle::Refusal::Unavailable };
        assert_eq!(convert(unknown).action, None);
    }

    fn agent(id: &str, state: &str) -> AgentStatus {
        AgentStatus {
            id: id.into(),
            title: format!("live {id}"),
            cwd: "/w".into(),
            started: 1,
            modified: 5,
            state: state.into(),
            controller: String::new(),
            actions: vec!["stop".into()],
            pr_links: vec![crate::PrLinkRow { repo: "a/b".into(), number: 1, url: "u".into() }],
        }
    }

    #[test]
    fn dormant_active_sessions_stay_listed_and_archived_agents_leave_the_active_groups() {
        let overview = Overview {
            agents: vec![agent("live", "idle"), agent("filed", "idle")],
            ended: Vec::new(),
            warnings: vec!["w".into()],
        };
        let members = Membership {
            active: vec![convert(host_row("live", idle(false), 5)), convert(host_row("asleep", idle(false), 4))],
            live_archived: vec![convert(host_row("filed", archived(), 9))],
        };
        let history = vec![convert(host_row("old", archived(), 2)), convert(host_row("asleep", archived(), 4))];
        let known = [agent("asleep", "idle")];
        let lists = listed_sessions(overview, members, history, known.to_vec());
        assert_eq!(lists.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["live", "asleep"]);
        assert!(lists.agents[1].actions.is_empty() && lists.agents[1].state == "idle");
        assert_eq!(lists.agents[1].pr_links.len(), 1, "the links it had while running stay");
        assert_eq!(lists.ended.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["filed", "old"]);
        assert_eq!(lists.warnings, ["w"]);
    }

    /// A host that answers `session_list` from `rows` by scope and query, one row to a page.
    async fn host(server: DuplexStream, rows: Vec<mu_base::lifecycle::SessionRow>) -> Vec<Value> {
        let (r, mut w) = tokio::io::split(server);
        let mut lines = BufReader::new(r).lines();
        lines.next_line().await.unwrap();
        let hello = AgentLine::Hello {
            wire: WIRE,
            min_wire: Some(MIN_WIRE),
            version: "t".into(),
            host: Value::Null,
            codec: None,
        };
        w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
        let mut asked = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let ClientLine::Host { id, call, args } = serde_json::from_str(&line).unwrap() else { break };
            assert_eq!(call, SESSION_LIST);
            let want: ListArgs = serde_json::from_value(args.clone()).unwrap();
            asked.push(args);
            let matching: Vec<_> = rows
                .iter()
                .filter(|r| match want.scope {
                    Scope::Active => r.group != Group::Archived,
                    Scope::Archived => r.group == Group::Archived,
                    Scope::All => want.query == r.id.0,
                })
                .collect();
            let at: usize = want.cursor.as_deref().map_or(0, |c| c.parse().unwrap());
            let page = ListPage {
                rows: matching.iter().skip(at).take(1).map(|r| (*r).clone()).collect(),
                next_cursor: (at + 1 < matching.len()).then(|| (at + 1).to_string()),
            };
            let reply = AgentLine::HostReply { id, result: Ok(serde_json::to_value(page).unwrap()) };
            w.write_all(format!("{}\n", to_line(&reply)).as_bytes()).await.unwrap();
        }
        asked
    }

    #[tokio::test]
    async fn an_idle_session_beyond_ten_pages_remains_reachable() {
        let rows = (0..12).map(|i| host_row(&format!("session-{i}"), idle(false), 12 - i)).collect();
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(host(server, rows));
        let mut link = HostLink::open(client, Via::Host).await.unwrap();
        let members = membership_over(&mut link, &[]).await.unwrap();
        assert_eq!(members.active.last().unwrap().id, "session-11");
        link.close().await;
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn membership_reads_every_active_page_and_looks_up_only_live_agents_missing_from_them() {
        let rows = vec![
            host_row("a", idle(false), 3),
            host_row("b", idle(false), 2),
            host_row("filed", archived(), 9),
            host_row("old", archived(), 1),
        ];
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(host(server, rows));
        let mut link = HostLink::open(client, Via::Host).await.unwrap();
        let live = ["a", "filed", "draft"].map(String::from);
        let members = membership_over(&mut link, &live).await.unwrap();
        assert_eq!(members.active.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(members.live_archived.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["filed"]);
        link.close().await;
        let asked = peer.await.unwrap();
        assert_eq!(asked.len(), 4, "two Active pages and one lookup per missing live agent: {asked:?}");
    }
}
