//! The plan view: the current plan document, read from the host (`host::plans`). Its header is the review view's: the
//! name, then the session it names with a pin when pinned, else "following". A session with no plan shows nothing
//! below the header.
use super::document::{self, Doc};
use super::{Icon, ViewCtx, dim, icon, meta, separator, small, ui};
use crate::bridge::HostProxy;
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, div};
use mu_front::host::plans::{READ_FILE, ReadFile};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::Path;

/// The session a document view shows: the one the tab follows, or the one it is pinned to (the header names it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Following,
    Pinned(String),
}

/// A document view's heading: its name, then the pinned session's title with a pin, or "following".
pub fn heading(t: &Theme, name: &str, scope: &Scope) -> Div {
    let h = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_w_0()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child(name.to_string()));
    match scope {
        Scope::Pinned(title) => h
            .child(press::truncated("pinned-title", ui(t).child(title.clone()), title.clone()))
            .child(icon(Icon::Pin, ty::BODY, t.secondary)),
        Scope::Following => h.child(small(t).child("following")),
    }
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, scope: &Scope, plan: Option<&Doc>) -> AnyElement {
    view_with(c, scope, plan, None)
}

pub fn view_with(c: &ViewCtx, scope: &Scope, plan: Option<&Doc>, scroll: Option<&ScrollHandle>) -> AnyElement {
    let t = c.t;
    let header = div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(heading(t, "Plan", scope))
        .when_some(plan, |h, d| {
            h.child(press::truncated("plan-title", meta(t).child(d.title.clone()), d.title.clone()))
        });
    let body = match plan {
        Some(d) => document::body_with(c, "plan-scroll", &d.body, scroll).into_any_element(),
        None => div().flex_1().into_any_element(),
    };
    dim(c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
}

/// The plan file the host handed out (a plan under review, or a parked plan), as a document. The host answers only
/// for a path it offered this connection (`plans::HandedOut`).
pub async fn load(host: &HostProxy, path: &Path) -> Result<Doc, String> {
    let text: String = call(host, READ_FILE, &ReadFile { path: path.into(), missing_ok: false }).await?;
    // gate: allow(swallowed-error) a path without a name has no title: an empty string
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Doc { title, body: mu_front::text::markdown::Markdown::new(text) })
}

/// A typed host call for the document, jobs, subagent and memory views: the reply decoded into `R`.
pub async fn call<A: Serialize, R: DeserializeOwned>(host: &HostProxy, name: &str, args: &A) -> Result<R, String> {
    let args = serde_json::to_value(args).map_err(|e| e.to_string())?;
    let reply = host.call(name, args).await?;
    serde_json::from_value(reply).map_err(|e| format!("{name}: {e}"))
}
