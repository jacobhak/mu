//! The sign-in screen shared by ChatGPT, MCP OAuth and gateway sign-in: the link and its instructions, waiting, the paste fallback, the risk warning, done, nothing stored,
//! the error; the ChatGPT account menu and the gateway's "Another provider" picker.
use super::login::row;
#[cfg(feature = "shots")]
use super::{Buttons, Field, List, Status, Tone};
use super::{Common, Link, Panel, Row};
use mu_front::flow::key::KeyOption;

/// The ChatGPT sign-in waits for the browser: the link, and the paste field as the fallback.
pub fn link(title: &str, url: &str, paste: &str, host: Option<String>) -> Panel {
    Panel::Link(Link {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        url: url.into(),
        waiting: "signing in with ChatGPT…".into(),
        paste: paste.into(),
        ..Link::default()
    })
}

/// A sign-in that is not one mu supports directly: the provider's own prompt, typed as `yes`.
#[cfg(feature = "shots")]
pub fn risk(title: &str, typed: &str, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: title.into(),
            host,
            status: Some(Status { tone: Tone::Warn, line: "This sign-in is not one mu supports directly.".into() }),
            notes: vec!["Continuing runs the provider's own sign-in on this host, with its access.".into()],
        },
        label: "Type \"yes\" to accept the risk and continue".into(),
        value: crate::ux::secret::Entry::plain(typed),
        placeholder: "yes".into(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Continue"), ..Buttons::default() },
    })
}

/// Signed in: the account, and where usage is managed.
#[cfg(feature = "shots")]
pub fn done(title: &str, account: &str, host: Option<String>) -> Panel {
    Panel::Facts(super::Facts {
        common: Common {
            title: title.into(),
            host,
            status: Some(Status { tone: Tone::Ok, line: format!("Signed in as {account}").into() }),
            notes: vec!["ChatGPT models now run on your ChatGPT plan. Manage usage in your ChatGPT settings.".into()],
        },
        blocks: Vec::new(),
        rows: Vec::new(),
        buttons: Buttons { leading: Vec::new(), primary: Some("Done"), ..Buttons::default() },
    })
}

/// The gateway's program ended without storing anything.
#[cfg(feature = "shots")]
pub fn nothing_stored(title: &str, provider: &str, host: Option<String>) -> Panel {
    Panel::Facts(super::Facts {
        common: Common {
            title: title.into(),
            host,
            status: Some(Status {
                tone: Tone::Warn,
                line: format!("No credentials were stored for {provider}.").into(),
            }),
            notes: vec!["Nothing was saved on this host.".into()],
        },
        blocks: Vec::new(),
        rows: Vec::new(),
        buttons: Buttons { leading: Vec::new(), primary: Some("Done"), ..Buttons::default() },
    })
}

/// The sign-in failed; the flow can start again.
#[cfg(feature = "shots")]
pub fn error(title: &str, why: &str, host: Option<String>) -> Panel {
    Panel::Facts(super::Facts {
        common: Common {
            title: title.into(),
            host,
            status: Some(Status { tone: Tone::Err, line: why.into() }),
            notes: Vec::new(),
        },
        blocks: Vec::new(),
        rows: Vec::new(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Try Again"), ..Buttons::default() },
    })
}

/// The ChatGPT menu of a saved account: sign in (again), sign out when signed in, forget the registration, cancel.
/// The rows pair with the choices a `KeyChoice` answer carries (`KeyOption::SignIn`, ...).
pub fn account_rows(signed_in: bool) -> Vec<(Row, KeyOption)> {
    let mut rows = vec![(
        row(if signed_in { "Sign in again" } else { "Sign in" }, "reauthorize this mu's registration", false),
        KeyOption::SignIn,
    )];
    if signed_in {
        rows.push((row("Sign out", "drop the tokens and revoke them", false), KeyOption::SignOut));
    }
    rows.push((
        row("Use a different ChatGPT account", "forget this registration, then sign in", false),
        KeyOption::Forget,
    ));
    rows.push((row("Cancel", "nothing changes", false), KeyOption::Cancel));
    rows
}

/// "Another provider": the gateway's providers, as a native picker of them.
#[cfg(feature = "shots")]
pub fn another_provider(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Another provider".into(),
            host,
            status: None,
            notes: vec!["Choose a provider. Its sign-in opens next, as for ChatGPT.".into()],
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// The sample screens the scenes draw.
#[cfg(feature = "shots")]
pub mod sample {
    use super::*;

    pub const LINK: &str = "https://auth.openai.com/oauth/authorize?client_id=app_mu&state=7Hc2";

    pub fn link_step() -> Panel {
        link("Sign in with ChatGPT", LINK, "", None)
    }

    pub fn mcp_link() -> Panel {
        let mut p = link(
            &crate::views::setup::mcp::login_title("linear"),
            "https://mcp.linear.app/authorize?client_id=mu&state=4Kp9",
            "",
            None,
        );
        if let Panel::Link(l) = &mut p {
            l.waiting = "waiting for the browser to finish signing in…".into();
        }
        p
    }

    pub fn risk_panel() -> Panel {
        risk("Sign in with Anthropic (omp)", "yes", None)
    }

    pub fn done_panel() -> Panel {
        done("Sign in with ChatGPT", "me@example.com", None)
    }

    pub fn nothing_stored_panel() -> Panel {
        nothing_stored("Sign in with Anthropic (omp)", "Anthropic", None)
    }

    pub fn error_panel() -> Panel {
        error("Sign in with ChatGPT", "Login failed: the redirect URL has no code", None)
    }

    pub fn account_panel() -> Panel {
        let rows = account_rows(true).into_iter().map(|(r, _)| r).collect();
        Panel::List(List {
            common: Common {
                title: "ChatGPT sign-in".into(),
                host: None,
                status: None,
                notes: vec!["Signed in as me@example.com".into()],
            },
            rows,
            selected: 0,
            blocks: Vec::new(),
            filter: String::new(),
            hints: vec![("↩", "Choose"), ("Esc", "Back")],
        })
    }

    pub fn another_provider_panel() -> Panel {
        another_provider(
            vec![row("Anthropic", "", false), row("GitHub Copilot", "", false), row("Google Gemini CLI", "", false)],
            None,
        )
    }
}
