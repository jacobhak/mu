//! `mu host --stdio`: a host process. It answers a front end's host calls (completions, models, keys, sign-ins,
//! MCP, sessions, plans, files, images, memory, state, directory) with no session and no turns behind it, over
//! the lines of an agent's socket carried on stdin and stdout (`ClientLine::Hello { host_only: true }`).
//!
//! The desktop app keeps one per host, so a tile that has no agent yet, the Settings window and the setup panel
//! have something to ask. It is built from the same pieces as an agent's host (`mu_tui::host::LocalHost`) and
//! starts plugins on use, as the agent does. It serves one connection: it ends when that closes (EOF or `Detach`)
//! or on a signal, holds no session, leaves no owner record and never counts as an agent (`mu agent list` does
//! not show it, so `idle_stop` has nothing to wait for).

use super::setup::{self, Setup};
use anyhow::Result;
use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
use mu_base::wire::{
    AgentLine, CODEC_V1, ClientLine, Decoded, MIN_WIRE, WIRE, decode_line, hello_range, negotiate_codec,
    negotiate_wire, to_line,
};
use mu_common::rpc::MAX_LINE;
use mu_tools::plugin;
use mu_tui::host::{Answer, Host, local::LocalHost};
use std::rc::Rc;
use tokio::sync::mpsc::unbounded_channel;

/// `sources`: also run the configured `[sessions] sources` for the session-list calls. Off by default: a desktop
/// that reaches this host already runs its own sources, and rows of this host's would nest.
pub fn run(sources: bool) -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let Setup { cfgs, ctx, host: plugins, providers, notice_rx, .. } = setup::setup(&cwd);
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    let code = local.block_on(&rt, async move {
        plugin::process::exit_on_signals();
        let (_done, _printer) = setup::spawn_notice_printer(notice_rx);
        plugins.set_interactive();
        let mut host = LocalHost::new(providers, ctx, plugins.clone(), cwd);
        if sources {
            host = host.with_session_sources(cfgs.mu.session_sources());
        }
        let host = Rc::new(host);
        let code = serve(host, tokio::io::stdin(), tokio::io::stdout()).await;
        plugins.shutdown_all().await;
        code
    });
    Ok(code)
}

/// Serves one connection on `input` and `output` until it ends. Exit code 0 when it ended as a connection does,
/// 1 when the hello was refused.
pub async fn serve<H: Host + 'static>(
    host: Rc<H>,
    input: impl tokio::io::AsyncRead + Unpin,
    output: impl tokio::io::AsyncWrite + Unpin + 'static,
) -> i32 {
    let mut lines = WireReader::new(input, MAX_LINE);
    let mut wire_out = WireWriter::new(output);
    let (out, mut out_rx) = unbounded_channel::<String>();
    // Replies go through the loop, so everything a call pushed before it ended is sent first.
    let (replies_tx, mut replies) = unbounded_channel::<String>();

    let negotiated = match lines.next_frame().await {
        Ok(ReadFrame::Value(v)) => match serde_json::from_value::<ClientLine>(v) {
            Ok(ClientLine::Hello { wire, min_wire, host_only: true, role, codec, .. }) => {
                let (client_min, client_max) = hello_range(wire, min_wire);
                negotiate_wire(MIN_WIRE, WIRE, client_min, client_max)
                    .map(|wire| {
                        let codec = negotiate_codec(wire, codec.as_deref());
                        (wire, role, codec)
                    })
                    .map_err(|e| e.to_string().replacen("the agent speaks", "this host process speaks", 1))
            }
            Ok(ClientLine::Hello { .. }) => {
                Err("this is a host process, not an agent: say `host_only` in the hello".to_string())
            }
            _ => Err("the first line must be a hello".to_string()),
        },
        _ => Err("no hello".to_string()),
    };
    let (wire, role, codec) = match negotiated {
        Ok(negotiated) => negotiated,
        Err(why) => {
            let _ = wire_out.send_line(&AgentLine::Error(why)).await;
            return 1;
        }
    };
    let greeting = AgentLine::Hello {
        wire,
        min_wire: Some(MIN_WIRE),
        version: env!("MU_VERSION").into(),
        host: serde_json::to_value(host.info()).unwrap_or_default(),
        codec: codec.clone(),
    };
    if wire_out.send_line(&greeting).await.is_err() {
        return 0;
    }
    if codec.as_deref() == Some(CODEC_V1) {
        wire_out.enable_deflate_v1();
        lines.enable_deflate_v1(Direction::ClientToAgent);
    }
    const HOST_BATCH_BYTES: usize = 64 * 1024;
    let writer = tokio::task::spawn_local(async move {
        while let Some(line) = out_rx.recv().await {
            wire_out.queue_json(&line);
            while wire_out.pending_bytes() < HOST_BATCH_BYTES {
                match out_rx.try_recv() {
                    Ok(next) => wire_out.queue_json(&next),
                    Err(_) => break,
                }
            }
            if wire_out.flush().await.is_err() {
                break;
            }
        }
    });

    let mut pushed = host.pushed();
    let mut transfer = super::migration::Transfer::default();
    loop {
        tokio::select! {
            next = lines.next_frame() => match next {
                Ok(ReadFrame::Eof) => break,
                Err(e) => {
                    eprintln!("mu host: unreadable stream from the client: {e}");
                    break;
                }
                Ok(ReadFrame::Oversized) => {
                    eprintln!("mu host: line longer than {} MiB dropped", MAX_LINE >> 20);
                }
                Ok(ReadFrame::Value(v)) => match decode_line::<ClientLine>(v) {
                    Decoded::Line(ClientLine::Detach) => break,
                    Decoded::Line(ClientLine::Host { id, call, args }) => {
                        let reply = move |result| to_line(&AgentLine::HostReply { id, result });
                        if let Some(error) = mu_front::host::usage::wire_error(&call, wire)
                            .or_else(|| mu_front::host::onboarding::call_error(&call, wire, role == mu_base::wire::Role::Control))
                        {
                            let _ = out.send(reply(Err(error)));
                            continue;
                        }
                        use mu_front::host::sessions::{NEW_AGENT, SESSION_ARCHIVE, SESSION_ARCHIVE_WIRE};
                        if call == SESSION_ARCHIVE && wire < SESSION_ARCHIVE_WIRE {
                            let _ = out.send(reply(Err(format!("the session archive requires wire {SESSION_ARCHIVE_WIRE}"))));
                            continue;
                        }
                        let controlling = role == mu_base::wire::Role::Control;
                        if let Some(error) = mu_base::lifecycle::call_error(&call, wire, controlling) {
                            let _ = out.send(reply(Err(error)));
                            continue;
                        }
                        if call == NEW_AGENT && args.get("local").is_some() {
                            if role != mu_base::wire::Role::Control {
                                let _ = out.send(reply(Err("only a controlling connection can launch an agent".into())));
                            } else {
                                let replies = replies_tx.clone();
                                tokio::task::spawn_local(async move {
                                    let result = mu_front::host::sessions::start_local_agent(args, wire).await;
                                    let _ = replies.send(reply(result));
                                });
                            }
                            continue;
                        }
                        if call == mu_front::migration::METHOD {
                            if wire < mu_front::migration::WIRE {
                                let _ = out.send(reply(Err(format!("session moves require wire {}", mu_front::migration::WIRE))));
                                continue;
                            }
                            match tokio::task::spawn_blocking(move || {
                                let result = transfer.call(args).map_err(|e| format!("{e:#}"));
                                (transfer, result)
                            }).await {
                                Ok((state, result)) => {
                                    transfer = state;
                                    let _ = out.send(reply(result));
                                }
                                Err(_) => return 1,
                            }
                            continue;
                        }
                        if call == mu_front::host::context::CONTEXT_CHANGE
                            || call == mu_front::host::agent_message::SEND
                            || (role != mu_base::wire::Role::Control && mu_front::host::context::mutation(&call))
                        {
                            let _ = out.send(reply(Err("this operation requires a controlling attachment".into())));
                            continue;
                        }
                        let answer = match call.as_str() {
                            mu_front::host::plans::PARKED_PLAN | mu_front::host::plans::PARKED_PLANS =>
                                crate::workflow::plans_cli::browser_call(&host.info().cwd, &call, args, wire)
                                    .expect("parked plan browser call"),
                            _ => host.call(&call, args),
                        };
                        match answer {
                            Answer::Ready(r) => {
                                drain(&mut pushed, &out);
                                let _ = out.send(reply(r));
                            }
                            Answer::Pending(fut) => {
                                let replies = replies_tx.clone();
                                tokio::task::spawn_local(async move {
                                    let _ = replies.send(reply(fut.await));
                                });
                            }
                        }
                    }
                    Decoded::Line(_) | Decoded::Unknown => {}
                    Decoded::Malformed(e) => eprintln!("mu host: unreadable line from the client: {e}"),
                },
                Ok(ReadFrame::Bad(e)) => eprintln!("mu host: unreadable line from the client: {e}"),
            },
            Some(p) = async { match pushed.as_mut() { Some(r) => r.recv().await, None => std::future::pending().await } } => {
                let _ = out.send(to_line(&AgentLine::Pushed { name: p.name, data: p.data }));
            }
            Some(line) = replies.recv() => {
                drain(&mut pushed, &out);
                let _ = out.send(line);
            }
        }
    }
    drop(out);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer).await;
    0
}

/// Sends what the host pushed so far, ahead of the reply that follows.
fn drain(
    pushed: &mut Option<tokio::sync::mpsc::UnboundedReceiver<mu_tui::host::Pushed>>,
    out: &tokio::sync::mpsc::UnboundedSender<String>,
) {
    while let Some(p) = pushed.as_mut().and_then(|r| r.try_recv().ok()) {
        let _ = out.send(to_line(&AgentLine::Pushed { name: p.name, data: p.data }));
    }
}
