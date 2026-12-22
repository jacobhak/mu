//! Canonical user-facing capabilities of mu, independent of client UI implementation.
//!
//! Clients (desktop, mobile) classify every variant exhaustively so adding a capability
//! forces an explicit decision and executable proof rather than silent drift.

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Domain {
    Conversation,
    Transcript,
    RequestsAndPlans,
    SupervisionAndTerminal,
    SessionsAndHosts,
    FilesAndChanges,
    GitHub,
    SettingsAndNotifications,
    Workspace,
}

impl Domain {
    pub const ALL: &'static [Domain] = &[
        Domain::Conversation,
        Domain::Transcript,
        Domain::RequestsAndPlans,
        Domain::SupervisionAndTerminal,
        Domain::SessionsAndHosts,
        Domain::FilesAndChanges,
        Domain::GitHub,
        Domain::SettingsAndNotifications,
        Domain::Workspace,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Domain::Conversation => "Conversation & Turn Control",
            Domain::Transcript => "Transcript & Inspection",
            Domain::RequestsAndPlans => "Approvals, Asks & Plans",
            Domain::SupervisionAndTerminal => "Supervision, Jobs & Terminal",
            Domain::SessionsAndHosts => "Sessions & Hosts",
            Domain::FilesAndChanges => "Files & Changes",
            Domain::GitHub => "GitHub Pull Requests",
            Domain::SettingsAndNotifications => "Settings & Notifications",
            Domain::Workspace => "Workspace",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Capability {
    // Conversation & Turn Control
    Prompt,
    QueueAndSteer,
    Interrupt,
    Retry,
    Compact,
    ThinkingLevel,
    ModelSwitch,
    ModelRoleSwitch,
    Modes,
    SkillsAndPrompts,
    RunHostShell,
    ReviewModelHandoff,
    PlanEntryModelChoice,
    DraftAndHistoryPersistence,

    // Transcript & Inspection
    TranscriptFolding,
    ThinkingVisibility,
    CopyAndQuote,
    ReplyPicker,
    ConversationFind,
    SubagentTranscript,
    ToolDiffColoring,
    SyntaxHighlighting,
    PromptImageQuickLook,
    ToolOutputQuickLook,

    // Approvals, Asks & Plans
    ApprovalDecision,
    ApprovalInlineRuleScoping,
    AskQuestion,
    AskStepBack,
    PlanReviewAndApprove,
    ParkedPlansAndDeliver,
    ProjectMcpTrustOffer,

    // Supervision, Jobs & Terminal
    BackgroundJobsInspectAndStop,
    KillAllJobs,
    TodoProgress,
    InteractivePtyTerminal,
    PtyScrollback,
    UsageInspection,
    UsageFilterAndRange,

    // Sessions & Hosts
    StartAttachDetachStop,
    SessionArchiveAndResume,
    SessionRenameForkRewind,
    SessionMove,
    ScheduledPrompts,
    MultipleHostsAndProfiles,
    HostMuUpdate,
    ForceTakeover,
    SecondHopRemoteAgents,

    // Files & Changes
    WorkingTreeAndBranchDiff,
    FileBrowserAndPreview,
    FileUploadAndDownload,

    // GitHub Pull Requests
    PullRequestListAndInspect,
    PullRequestCommentAndReview,
    PullRequestLinkedInSession,
    PullRequestMergeAndStack,
    PullRequestLifecycleEdit,
    PullRequestCommentEditDelete,
    PullRequestDismissReview,
    PullRequestCheckLogsAndRerun,
    PullRequestDiffNavigationAndViewed,
    PullRequestPagination,

    // Settings & Notifications
    AccountsAndAuth,
    ModelsAndRolesConfig,
    WebSearchConfig,
    McpConfig,
    MemoryConfig,
    PermissionsConfig,
    DependenciesAndAgentDefaults,
    DiagnosticsAndConfigView,
    AppearanceAndTextSize,
    HardwareShortcuts,
    ForegroundNotifications,
    BackgroundPushNotifications,

    // Workspace
    MultiSessionWorkspace,
}

impl Capability {
    pub const ALL: &'static [Capability] = &[
        Capability::Prompt,
        Capability::QueueAndSteer,
        Capability::Interrupt,
        Capability::Retry,
        Capability::Compact,
        Capability::ThinkingLevel,
        Capability::ModelSwitch,
        Capability::ModelRoleSwitch,
        Capability::Modes,
        Capability::SkillsAndPrompts,
        Capability::RunHostShell,
        Capability::ReviewModelHandoff,
        Capability::PlanEntryModelChoice,
        Capability::DraftAndHistoryPersistence,
        Capability::TranscriptFolding,
        Capability::ThinkingVisibility,
        Capability::CopyAndQuote,
        Capability::ReplyPicker,
        Capability::ConversationFind,
        Capability::SubagentTranscript,
        Capability::ToolDiffColoring,
        Capability::SyntaxHighlighting,
        Capability::PromptImageQuickLook,
        Capability::ToolOutputQuickLook,
        Capability::ApprovalDecision,
        Capability::ApprovalInlineRuleScoping,
        Capability::AskQuestion,
        Capability::AskStepBack,
        Capability::PlanReviewAndApprove,
        Capability::ParkedPlansAndDeliver,
        Capability::ProjectMcpTrustOffer,
        Capability::BackgroundJobsInspectAndStop,
        Capability::KillAllJobs,
        Capability::TodoProgress,
        Capability::InteractivePtyTerminal,
        Capability::PtyScrollback,
        Capability::UsageInspection,
        Capability::UsageFilterAndRange,
        Capability::StartAttachDetachStop,
        Capability::SessionArchiveAndResume,
        Capability::SessionRenameForkRewind,
        Capability::SessionMove,
        Capability::ScheduledPrompts,
        Capability::MultipleHostsAndProfiles,
        Capability::HostMuUpdate,
        Capability::ForceTakeover,
        Capability::SecondHopRemoteAgents,
        Capability::WorkingTreeAndBranchDiff,
        Capability::FileBrowserAndPreview,
        Capability::FileUploadAndDownload,
        Capability::PullRequestListAndInspect,
        Capability::PullRequestCommentAndReview,
        Capability::PullRequestLinkedInSession,
        Capability::PullRequestMergeAndStack,
        Capability::PullRequestLifecycleEdit,
        Capability::PullRequestCommentEditDelete,
        Capability::PullRequestDismissReview,
        Capability::PullRequestCheckLogsAndRerun,
        Capability::PullRequestDiffNavigationAndViewed,
        Capability::PullRequestPagination,
        Capability::AccountsAndAuth,
        Capability::ModelsAndRolesConfig,
        Capability::WebSearchConfig,
        Capability::McpConfig,
        Capability::MemoryConfig,
        Capability::PermissionsConfig,
        Capability::DependenciesAndAgentDefaults,
        Capability::DiagnosticsAndConfigView,
        Capability::AppearanceAndTextSize,
        Capability::HardwareShortcuts,
        Capability::ForegroundNotifications,
        Capability::BackgroundPushNotifications,
        Capability::MultiSessionWorkspace,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Capability::Prompt => "conversation.prompt",
            Capability::QueueAndSteer => "conversation.queue_and_steer",
            Capability::Interrupt => "conversation.interrupt",
            Capability::Retry => "conversation.retry",
            Capability::Compact => "conversation.compact",
            Capability::ThinkingLevel => "conversation.thinking_level",
            Capability::ModelSwitch => "conversation.model_switch",
            Capability::ModelRoleSwitch => "conversation.model_role_switch",
            Capability::Modes => "conversation.modes",
            Capability::SkillsAndPrompts => "conversation.skills_and_prompts",
            Capability::RunHostShell => "conversation.run_host_shell",
            Capability::ReviewModelHandoff => "conversation.review_model_handoff",
            Capability::PlanEntryModelChoice => "conversation.plan_entry_model_choice",
            Capability::DraftAndHistoryPersistence => "conversation.draft_and_history_persistence",
            Capability::TranscriptFolding => "transcript.folding",
            Capability::ThinkingVisibility => "transcript.thinking_visibility",
            Capability::CopyAndQuote => "transcript.copy_and_quote",
            Capability::ReplyPicker => "transcript.reply_picker",
            Capability::ConversationFind => "transcript.find",
            Capability::SubagentTranscript => "transcript.subagent_transcript",
            Capability::ToolDiffColoring => "transcript.tool_diff_coloring",
            Capability::SyntaxHighlighting => "transcript.syntax_highlighting",
            Capability::PromptImageQuickLook => "transcript.prompt_image_quick_look",
            Capability::ToolOutputQuickLook => "transcript.tool_output_quick_look",
            Capability::ApprovalDecision => "requests.approval_decision",
            Capability::ApprovalInlineRuleScoping => "requests.approval_inline_rule_scoping",
            Capability::AskQuestion => "requests.ask_question",
            Capability::AskStepBack => "requests.ask_step_back",
            Capability::PlanReviewAndApprove => "requests.plan_review_and_approve",
            Capability::ParkedPlansAndDeliver => "requests.parked_plans_and_deliver",
            Capability::ProjectMcpTrustOffer => "requests.project_mcp_trust_offer",
            Capability::BackgroundJobsInspectAndStop => "supervision.jobs_inspect_and_stop",
            Capability::KillAllJobs => "supervision.kill_all_jobs",
            Capability::TodoProgress => "supervision.todo_progress",
            Capability::InteractivePtyTerminal => "supervision.interactive_pty_terminal",
            Capability::PtyScrollback => "supervision.pty_scrollback",
            Capability::UsageInspection => "supervision.usage_inspection",
            Capability::UsageFilterAndRange => "supervision.usage_filter_and_range",
            Capability::StartAttachDetachStop => "sessions.start_attach_detach_stop",
            Capability::SessionArchiveAndResume => "sessions.archive_and_resume",
            Capability::SessionRenameForkRewind => "sessions.rename_fork_rewind",
            Capability::SessionMove => "sessions.move",
            Capability::ScheduledPrompts => "sessions.scheduled_prompts",
            Capability::MultipleHostsAndProfiles => "sessions.multiple_hosts_and_profiles",
            Capability::HostMuUpdate => "sessions.host_mu_update",
            Capability::ForceTakeover => "sessions.force_takeover",
            Capability::SecondHopRemoteAgents => "sessions.second_hop_remote_agents",
            Capability::WorkingTreeAndBranchDiff => "files.working_tree_and_branch_diff",
            Capability::FileBrowserAndPreview => "files.browser_and_preview",
            Capability::FileUploadAndDownload => "files.upload_and_download",
            Capability::PullRequestListAndInspect => "github.pr_list_and_inspect",
            Capability::PullRequestCommentAndReview => "github.pr_comment_and_review",
            Capability::PullRequestLinkedInSession => "github.pr_linked_in_session",
            Capability::PullRequestMergeAndStack => "github.pr_merge_and_stack",
            Capability::PullRequestLifecycleEdit => "github.pr_lifecycle_edit",
            Capability::PullRequestCommentEditDelete => "github.pr_comment_edit_delete",
            Capability::PullRequestDismissReview => "github.pr_dismiss_review",
            Capability::PullRequestCheckLogsAndRerun => "github.pr_check_logs_and_rerun",
            Capability::PullRequestDiffNavigationAndViewed => "github.pr_diff_navigation_and_viewed",
            Capability::PullRequestPagination => "github.pr_pagination",
            Capability::AccountsAndAuth => "settings.accounts_and_auth",
            Capability::ModelsAndRolesConfig => "settings.models_and_roles",
            Capability::WebSearchConfig => "settings.web_search",
            Capability::McpConfig => "settings.mcp",
            Capability::MemoryConfig => "settings.memory",
            Capability::PermissionsConfig => "settings.permissions",
            Capability::DependenciesAndAgentDefaults => "settings.dependencies_and_agent_defaults",
            Capability::DiagnosticsAndConfigView => "settings.diagnostics_and_config_view",
            Capability::AppearanceAndTextSize => "settings.appearance_and_text_size",
            Capability::HardwareShortcuts => "settings.hardware_shortcuts",
            Capability::ForegroundNotifications => "settings.foreground_notifications",
            Capability::BackgroundPushNotifications => "settings.background_push_notifications",
            Capability::MultiSessionWorkspace => "workspace.multi_session",
        }
    }

    pub const fn domain(self) -> Domain {
        match self {
            Capability::Prompt
            | Capability::QueueAndSteer
            | Capability::Interrupt
            | Capability::Retry
            | Capability::Compact
            | Capability::ThinkingLevel
            | Capability::ModelSwitch
            | Capability::ModelRoleSwitch
            | Capability::Modes
            | Capability::SkillsAndPrompts
            | Capability::RunHostShell
            | Capability::ReviewModelHandoff
            | Capability::PlanEntryModelChoice
            | Capability::DraftAndHistoryPersistence => Domain::Conversation,
            Capability::TranscriptFolding
            | Capability::ThinkingVisibility
            | Capability::CopyAndQuote
            | Capability::ReplyPicker
            | Capability::ConversationFind
            | Capability::SubagentTranscript
            | Capability::ToolDiffColoring
            | Capability::SyntaxHighlighting
            | Capability::PromptImageQuickLook
            | Capability::ToolOutputQuickLook => Domain::Transcript,
            Capability::ApprovalDecision
            | Capability::ApprovalInlineRuleScoping
            | Capability::AskQuestion
            | Capability::AskStepBack
            | Capability::PlanReviewAndApprove
            | Capability::ParkedPlansAndDeliver
            | Capability::ProjectMcpTrustOffer => Domain::RequestsAndPlans,
            Capability::BackgroundJobsInspectAndStop
            | Capability::KillAllJobs
            | Capability::TodoProgress
            | Capability::InteractivePtyTerminal
            | Capability::PtyScrollback
            | Capability::UsageInspection
            | Capability::UsageFilterAndRange => Domain::SupervisionAndTerminal,
            Capability::StartAttachDetachStop
            | Capability::SessionArchiveAndResume
            | Capability::SessionRenameForkRewind
            | Capability::SessionMove
            | Capability::ScheduledPrompts
            | Capability::MultipleHostsAndProfiles
            | Capability::HostMuUpdate
            | Capability::ForceTakeover
            | Capability::SecondHopRemoteAgents => Domain::SessionsAndHosts,
            Capability::WorkingTreeAndBranchDiff
            | Capability::FileBrowserAndPreview
            | Capability::FileUploadAndDownload => Domain::FilesAndChanges,
            Capability::PullRequestListAndInspect
            | Capability::PullRequestCommentAndReview
            | Capability::PullRequestLinkedInSession
            | Capability::PullRequestMergeAndStack
            | Capability::PullRequestLifecycleEdit
            | Capability::PullRequestCommentEditDelete
            | Capability::PullRequestDismissReview
            | Capability::PullRequestCheckLogsAndRerun
            | Capability::PullRequestDiffNavigationAndViewed
            | Capability::PullRequestPagination => Domain::GitHub,
            Capability::AccountsAndAuth
            | Capability::ModelsAndRolesConfig
            | Capability::WebSearchConfig
            | Capability::McpConfig
            | Capability::MemoryConfig
            | Capability::PermissionsConfig
            | Capability::DependenciesAndAgentDefaults
            | Capability::DiagnosticsAndConfigView
            | Capability::AppearanceAndTextSize
            | Capability::HardwareShortcuts
            | Capability::ForegroundNotifications
            | Capability::BackgroundPushNotifications => Domain::SettingsAndNotifications,
            Capability::MultiSessionWorkspace => Domain::Workspace,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Capability::Prompt => "Send prompts and attachments",
            Capability::QueueAndSteer => "Queue follow-ups and steer busy turns",
            Capability::Interrupt => "Interrupt a running turn",
            Capability::Retry => "Retry an unanswered or aborted turn",
            Capability::Compact => "Compact session context",
            Capability::ThinkingLevel => "Change thinking level",
            Capability::ModelSwitch => "Search and switch models",
            Capability::ModelRoleSwitch => "Switch to a saved @role",
            Capability::Modes => "Run host-expanded modes",
            Capability::SkillsAndPrompts => "Inspect and invoke skills and custom prompts",
            Capability::RunHostShell => "Run ad-hoc host shell commands (!cmd / !!cmd)",
            Capability::ReviewModelHandoff => "Choose handoff model and see context impact in plan review",
            Capability::PlanEntryModelChoice => "Choose per-role models when entering plan mode",
            Capability::DraftAndHistoryPersistence => "Persist unsent drafts and prompt history across restarts",
            Capability::TranscriptFolding => "Fold and expand tool work in the transcript",
            Capability::ThinkingVisibility => "Toggle thinking visibility",
            Capability::CopyAndQuote => "Copy and quote transcript blocks",
            Capability::ReplyPicker => "Select fine-grained reply units (sentence/word/code block)",
            Capability::ConversationFind => "Find text across the conversation",
            Capability::SubagentTranscript => "Inspect child subagent transcripts",
            Capability::ToolDiffColoring => "Render add/remove diff colors in transcript tool cards",
            Capability::SyntaxHighlighting => "Syntax-highlight fenced code and tool output",
            Capability::PromptImageQuickLook => "Preview prompt images and downloaded host files",
            Capability::ToolOutputQuickLook => "Quick Look directly on tool output blocks",
            Capability::ApprovalDecision => "Approve or deny tool requests",
            Capability::ApprovalInlineRuleScoping => "Widen or persist permission rules inline at approval time",
            Capability::AskQuestion => "Answer structured agent questions",
            Capability::AskStepBack => "Step back to a previous question in a sequential ask",
            Capability::PlanReviewAndApprove => "Review, refine, park or approve a plan",
            Capability::ParkedPlansAndDeliver => "Browse parked plans and run /deliver",
            Capability::ProjectMcpTrustOffer => "Accept project MCP trust offers on connect",
            Capability::BackgroundJobsInspectAndStop => "Inspect live background jobs, tail output and stop a job",
            Capability::KillAllJobs => "Stop all running background jobs at once",
            Capability::TodoProgress => "Inspect todo progress",
            Capability::InteractivePtyTerminal => "Attach to and interact with an agent-started PTY",
            Capability::PtyScrollback => "Scroll back through PTY terminal history",
            Capability::UsageInspection => "Inspect profile costs, tokens and provider limits",
            Capability::UsageFilterAndRange => "Filter usage by tab and date range",
            Capability::StartAttachDetachStop => "Start, attach, observe, detach, restart and stop agents",
            Capability::SessionArchiveAndResume => "Browse, search and resume archived sessions",
            Capability::SessionRenameForkRewind => "Rename, fork and rewind sessions",
            Capability::SessionMove => "Move an idle session between hosts",
            Capability::ScheduledPrompts => "Create, list and cancel scheduled prompts",
            Capability::MultipleHostsAndProfiles => "Connect to multiple hosts and mu profiles",
            Capability::HostMuUpdate => "Check and update mu and CLI runtimes on the connected host",
            Capability::ForceTakeover => "Force-takeover a busy session",
            Capability::SecondHopRemoteAgents => "List and start agents on second-hop [remote.NAME] hosts",
            Capability::WorkingTreeAndBranchDiff => "Inspect working-tree and branch diffs and quote lines",
            Capability::FileBrowserAndPreview => "Browse host folders and preview files",
            Capability::FileUploadAndDownload => "Upload files to the host and download/share host files",
            Capability::PullRequestListAndInspect => {
                "List pull requests and inspect checks, reviews, threads, commits and diffs"
            }
            Capability::PullRequestCommentAndReview => {
                "Comment on PR conversations/diff lines, reply/resolve threads and submit reviews"
            }
            Capability::PullRequestLinkedInSession => "See and open the branch's linked PR directly from a session",
            Capability::PullRequestMergeAndStack => "Merge, auto-merge, update branch, or stack-merge/rebase PRs",
            Capability::PullRequestLifecycleEdit => "Close/reopen, toggle draft/ready and edit PR title or body",
            Capability::PullRequestCommentEditDelete => "Edit or delete posted PR comments",
            Capability::PullRequestDismissReview => "Dismiss submitted PR reviews",
            Capability::PullRequestCheckLogsAndRerun => "Inspect CI check logs and rerun failed checks",
            Capability::PullRequestDiffNavigationAndViewed => {
                "Find in PR diffs, toggle split/whitespace, mark viewed and jump commits/threads"
            }
            Capability::PullRequestPagination => "Paginate pull request lists beyond the first page",
            Capability::AccountsAndAuth => "Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway",
            Capability::ModelsAndRolesConfig => "Manage model roles and model sets",
            Capability::WebSearchConfig => "Configure web search backend",
            Capability::McpConfig => "Manage MCP servers and OAuth sign-in",
            Capability::MemoryConfig => "Inspect and edit memory files, notes and history",
            Capability::PermissionsConfig => "Configure permission mode and rules",
            Capability::DependenciesAndAgentDefaults => "Manage host dependencies and agent defaults",
            Capability::DiagnosticsAndConfigView => "Inspect host diagnostics and effective config.toml",
            Capability::AppearanceAndTextSize => "Customize appearance and text size",
            Capability::HardwareShortcuts => "Use and rebind hardware keyboard shortcuts",
            Capability::ForegroundNotifications => "Show in-app alerts and haptics when agents wait or finish",
            Capability::BackgroundPushNotifications => "Deliver OS push notifications while the app is backgrounded",
            Capability::MultiSessionWorkspace => "Work across multiple sessions side by side (wide iPad / desktop)",
        }
    }
}

/// Render a Markdown capability parity document from a client's classification function.
pub fn render_parity_doc(header: &str, classify: impl Fn(Capability) -> (&'static str, &'static str)) -> String {
    let mut out = String::new();
    out.push_str(header);
    if !header.ends_with('\n') {
        out.push('\n');
    }
    for &domain in Domain::ALL {
        let _ = writeln!(out, "\n## {}\n", domain.title());
        out.push_str("| Capability | Status | Detail |\n");
        out.push_str("| --- | --- | --- |\n");
        for &cap in Capability::ALL {
            if cap.domain() != domain {
                continue;
            }
            let (status, detail) = classify(cap);
            let _ = writeln!(out, "| {} | {} | {} |", cap.title(), status, detail);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn capability_ids_are_unique_and_non_empty() {
        let mut ids = BTreeSet::new();
        for &cap in Capability::ALL {
            assert!(!cap.id().is_empty());
            assert!(!cap.title().is_empty());
            assert!(ids.insert(cap.id()), "duplicate capability id: {}", cap.id());
        }
    }

    #[test]
    fn every_domain_has_at_least_one_capability() {
        for &domain in Domain::ALL {
            assert!(Capability::ALL.iter().any(|c| c.domain() == domain), "domain {:?} has no capabilities", domain);
        }
    }
}
