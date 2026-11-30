//! Scenes beyond the core tabs: each module adds the scenarios of one area of `docs/design/gui-sketch.md`, "Not
//! sketched yet". A scene is a set of tabs and an optional overlay (`shell::Scene`); `C-x .` and `C-x ,` step through
//! them, and `MU_SKETCH_SCENE` (a name or an index) opens on one.
//!
//! Each module owns its session ids, from its own range, so they never collide.
use crate::data::Session;
use crate::shell::Scene;

pub mod app;
pub mod drafts;
pub mod requests;
pub mod setup;
pub mod transcript;
pub mod workspace;

pub fn scenes() -> Vec<Scene> {
    let mut out = vec![];
    out.extend(transcript::scenes());
    out.extend(requests::scenes());
    out.extend(workspace::scenes());
    out.extend(setup::scenes());
    out.extend(app::scenes());
    out.extend(drafts::scenes());
    out
}

pub fn sessions() -> Vec<Session> {
    let mut out = vec![];
    out.extend(transcript::sessions());
    out.extend(requests::sessions());
    out.extend(workspace::sessions());
    out.extend(setup::sessions());
    out.extend(app::sessions());
    out.extend(drafts::sessions());
    out
}
