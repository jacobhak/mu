use super::*;
use crate::host::{Answer, decode, encode};
use crate::panels::usage::{HostKey, UsagePanel};
use mu_common::paths::Home;
use mu_front::host::usage::{
    USAGE, UsageArgs, UsageRange, UsageReply,
    remote::{Issue, Target, discover, query_link},
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(75);

type Report = Box<dyn FnMut(Result<UsageReply, Issue>, bool)>;

impl App {
    pub(super) fn open_usage(&mut self) {
        self.open_overlay(Overlay::Usage { st: Box::default() });
        self.service_usage();
    }

    pub(super) fn service_usage(&mut self) {
        let Some(Overlay::Usage { st }) = &mut self.dialogs.shown else { return };
        let Some((request, range)) = st.take_query() else { return };
        let mut report = report_to(&self.ui_tx, request, HostKey::Local);
        let home = Home::from_env();
        if self.host.is_remote() {
            match std::env::current_exe() {
                Ok(exe) => {
                    let cmd = format!("exec {} host --stdio", mu_common::text::sh_quote(&exe.to_string_lossy()));
                    tokio::task::spawn_local(query_link(home.clone(), Target::Host(cmd), Some(range), report));
                }
                Err(e) => report(Err(Issue::Failed(e.to_string())), true),
            }
        } else {
            tokio::task::spawn_local(query_host(self.host.clone(), range, report));
        }

        if self.host.is_remote() {
            st.expect(HostKey::Attached);
            let mut report = report_to(&self.ui_tx, request, HostKey::Attached);
            if self.host.info().profile.as_deref() == home.profile() {
                tokio::task::spawn_local(query_host(self.host.clone(), range, report));
            } else {
                report(Err(Issue::Failed("The attached host uses a different profile.".into())), true);
            }
        }
        let tx = self.ui_tx.clone();
        tokio::task::spawn_local(async move {
            let targets = discover(&home).await;
            let _ = tx.send(UiMsg::Host(Box::new({
                let names = targets.keys().cloned().collect();
                move |app| {
                    if let Some(st) = panel(app, request) {
                        st.discovered(names);
                    }
                }
            })));
            for (name, target) in targets {
                let report = report_to(&tx, request, HostKey::Remote(name));
                tokio::task::spawn_local(query_link(home.clone(), target, Some(range), report));
            }
        });
    }
}

fn panel(app: &mut App, request: Uuid) -> Option<&mut UsagePanel> {
    match &mut app.dialogs.shown {
        Some(Overlay::Usage { st }) if st.request() == Some(request) => Some(st),
        _ => None,
    }
}

fn report_to(tx: &UnboundedSender<UiMsg>, request: Uuid, name: HostKey) -> Report {
    let tx = tx.clone();
    Box::new(move |result, done| {
        let name = name.clone();
        let _ = tx.send(UiMsg::Host(Box::new(move |app| {
            if let Some(st) = panel(app, request) {
                st.answer(name, result, done);
            }
        })));
    })
}

async fn query_host(host: Rc<dyn Host>, range: UsageRange, mut report: Report) {
    for refresh_limits in [false, true] {
        let answer = host.call(USAGE, encode(&UsageArgs { range, refresh_limits, limits_only: false }));
        let reply = match answer {
            Answer::Ready(r) => r,
            Answer::Pending(fut) => {
                tokio::time::timeout(WAIT, fut).await.unwrap_or_else(|_| Err("usage request timed out".into()))
            }
        };
        let result = decode(reply).map_err(Issue::Failed);
        let done = refresh_limits || result.is_err();
        report(result, done);
        if done {
            break;
        }
    }
}
