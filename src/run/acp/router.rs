//! Bridges `agent-client-protocol`'s dual-stack `AgentProtocolRouter` (v1 + v2) over stdio
//! into mu's single-threaded `LocalSet` server loop.

use agent_client_protocol::{
    Agent, ByteStreams, Client, ConnectTo, on_receive_notification, on_receive_request, v1, v2,
};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// Active client connection, fixed once `initialize` selects v1 or v2.
#[derive(Clone)]
pub(super) enum Wire {
    V1(v1::ConnectionTo<Client>),
    V2(v2::ConnectionTo<Client>),
}

/// Typed requests and notifications forwarded from the SDK router to the server loop.
pub(super) enum Inbound {
    // --- ACP v1 ---
    V1Initialize(
        Box<v1::schema::InitializeRequest>,
        v1::Responder<v1::schema::InitializeResponse>,
        v1::ConnectionTo<Client>,
    ),
    V1NewSession(v1::schema::NewSessionRequest, v1::Responder<v1::schema::NewSessionResponse>),
    V1ListSessions(v1::schema::ListSessionsRequest, v1::Responder<v1::schema::ListSessionsResponse>),
    V1LoadSession(v1::schema::LoadSessionRequest, v1::Responder<v1::schema::LoadSessionResponse>),
    V1ResumeSession(v1::schema::ResumeSessionRequest, v1::Responder<v1::schema::ResumeSessionResponse>),
    V1Prompt(v1::schema::PromptRequest, v1::Responder<v1::schema::PromptResponse>),
    V1SetConfigOption(
        v1::schema::SetSessionConfigOptionRequest,
        v1::Responder<v1::schema::SetSessionConfigOptionResponse>,
    ),
    V1SetMode(v1::schema::SetSessionModeRequest, v1::Responder<v1::schema::SetSessionModeResponse>),
    V1CloseSession(v1::schema::CloseSessionRequest, v1::Responder<v1::schema::CloseSessionResponse>),
    V1DeleteSession(v1::schema::DeleteSessionRequest, v1::Responder<v1::schema::DeleteSessionResponse>),
    V1Cancel(v1::schema::CancelNotification),
    V1CancelRequest(v1::schema::CancelRequestNotification),

    // --- ACP v2 ---
    V2Initialize(
        Box<v2::schema::InitializeRequest>,
        v2::Responder<v2::schema::InitializeResponse>,
        v2::ConnectionTo<Client>,
    ),
    V2NewSession(v2::schema::NewSessionRequest, v2::Responder<v2::schema::NewSessionResponse>),
    V2ListSessions(v2::schema::ListSessionsRequest, v2::Responder<v2::schema::ListSessionsResponse>),
    V2ResumeSession(v2::schema::ResumeSessionRequest, v2::Responder<v2::schema::ResumeSessionResponse>),
    V2Prompt(v2::schema::PromptRequest, v2::Responder<v2::schema::PromptResponse>),
    V2SetConfigOption(
        v2::schema::SetSessionConfigOptionRequest,
        v2::Responder<v2::schema::SetSessionConfigOptionResponse>,
    ),
    V2CloseSession(v2::schema::CloseSessionRequest, v2::Responder<v2::schema::CloseSessionResponse>),
    V2DeleteSession(v2::schema::DeleteSessionRequest, v2::Responder<v2::schema::DeleteSessionResponse>),
    V2CancelToolCall(v2::schema::CancelToolCallRequest, v2::Responder<v2::schema::CancelToolCallResponse>),
    V2CancelTerminal(v2::schema::CancelTerminalRequest, v2::Responder<v2::schema::CancelTerminalResponse>),
    V2Cancel(v2::schema::CancelSessionNotification),
    V2CancelRequest(v2::schema::CancelRequestNotification),
}

fn v1_agent(tx: UnboundedSender<Inbound>) -> impl ConnectTo<Client> {
    let t_init = tx.clone();
    let t_new = tx.clone();
    let t_list = tx.clone();
    let t_load = tx.clone();
    let t_resume = tx.clone();
    let t_prompt = tx.clone();
    let t_cfg = tx.clone();
    let t_mode = tx.clone();
    let t_close = tx.clone();
    let t_del = tx.clone();
    let t_cancel = tx.clone();
    let t_cancel_req = tx;

    Agent
        .v1()
        .on_receive_request(
            async move |req: v1::schema::InitializeRequest, responder, cx| {
                let _ = t_init.send(Inbound::V1Initialize(Box::new(req), responder, cx));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::NewSessionRequest, responder, _cx| {
                let _ = t_new.send(Inbound::V1NewSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::ListSessionsRequest, responder, _cx| {
                let _ = t_list.send(Inbound::V1ListSessions(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::LoadSessionRequest, responder, _cx| {
                let _ = t_load.send(Inbound::V1LoadSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::ResumeSessionRequest, responder, _cx| {
                let _ = t_resume.send(Inbound::V1ResumeSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::PromptRequest, responder, _cx| {
                let _ = t_prompt.send(Inbound::V1Prompt(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::SetSessionConfigOptionRequest, responder, _cx| {
                let _ = t_cfg.send(Inbound::V1SetConfigOption(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::SetSessionModeRequest, responder, _cx| {
                let _ = t_mode.send(Inbound::V1SetMode(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::CloseSessionRequest, responder, _cx| {
                let _ = t_close.send(Inbound::V1CloseSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v1::schema::DeleteSessionRequest, responder, _cx| {
                let _ = t_del.send(Inbound::V1DeleteSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            async move |notif: v1::schema::CancelNotification, _cx| {
                let _ = t_cancel.send(Inbound::V1Cancel(notif));
                Ok(())
            },
            on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: v1::schema::CancelRequestNotification, _cx| {
                let _ = t_cancel_req.send(Inbound::V1CancelRequest(notif));
                Ok(())
            },
            on_receive_notification!(),
        )
}

fn v2_agent(tx: UnboundedSender<Inbound>) -> impl ConnectTo<Client> {
    let t_init = tx.clone();
    let t_new = tx.clone();
    let t_list = tx.clone();
    let t_resume = tx.clone();
    let t_prompt = tx.clone();
    let t_cfg = tx.clone();
    let t_close = tx.clone();
    let t_del = tx.clone();
    let t_cancel_tc = tx.clone();
    let t_cancel_term = tx.clone();
    let t_cancel = tx.clone();
    let t_cancel_req = tx;

    Agent
        .v2()
        .on_receive_request(
            async move |req: v2::schema::InitializeRequest, responder, cx| {
                let _ = t_init.send(Inbound::V2Initialize(Box::new(req), responder, cx));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::NewSessionRequest, responder, _cx| {
                let _ = t_new.send(Inbound::V2NewSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::ListSessionsRequest, responder, _cx| {
                let _ = t_list.send(Inbound::V2ListSessions(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::ResumeSessionRequest, responder, _cx| {
                let _ = t_resume.send(Inbound::V2ResumeSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::PromptRequest, responder, _cx| {
                let _ = t_prompt.send(Inbound::V2Prompt(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::SetSessionConfigOptionRequest, responder, _cx| {
                let _ = t_cfg.send(Inbound::V2SetConfigOption(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::CloseSessionRequest, responder, _cx| {
                let _ = t_close.send(Inbound::V2CloseSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::DeleteSessionRequest, responder, _cx| {
                let _ = t_del.send(Inbound::V2DeleteSession(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::CancelToolCallRequest, responder, _cx| {
                let _ = t_cancel_tc.send(Inbound::V2CancelToolCall(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async move |req: v2::schema::CancelTerminalRequest, responder, _cx| {
                let _ = t_cancel_term.send(Inbound::V2CancelTerminal(req, responder));
                Ok(())
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            async move |notif: v2::schema::CancelSessionNotification, _cx| {
                let _ = t_cancel.send(Inbound::V2Cancel(notif));
                Ok(())
            },
            on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: v2::schema::CancelRequestNotification, _cx| {
                let _ = t_cancel_req.send(Inbound::V2CancelRequest(notif));
                Ok(())
            },
            on_receive_notification!(),
        )
}

/// Runs the dual-stack ACP protocol router over stdio until EOF or transport error.
pub(super) async fn serve_stdio(tx: UnboundedSender<Inbound>) {
    let transport = ByteStreams::new(tokio::io::stdout().compat_write(), tokio::io::stdin().compat());
    let router = Agent.protocol_router().with_v1(v1_agent(tx.clone())).with_v2(v2_agent(tx));
    let _ = router.connect_to(transport).await;
}
