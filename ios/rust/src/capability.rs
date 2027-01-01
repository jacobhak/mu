//! Capability-level mobile parity contract, executable bridge conformance checks,
//! protocol exhaustiveness guards and parity-doc verification.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use mu_base::events::Command;
use mu_front::capability::{Capability, render_parity_doc};
use mu_front::commands::COMMANDS;

/// Ratchet: the exact count of `Deferred` capabilities below.
/// Never raise without an explicit decision; lower it whenever a deferred capability ships.
const MAX_DEFERRED: usize = 10;

/// Ratchet: built-in slash commands in `mu_front::commands::COMMANDS` that remain unavailable
/// as typed slash commands on mobile (because a native control replaces them or the capability
/// is deferred).
const MAX_UNAVAILABLE_SLASH_COMMANDS: usize = 10;

#[derive(Clone, Copy)]
enum Proof {
    /// Verified by an `ios/UITests/*.swift` test method (`FileStem.testMethod`).
    UiTest(&'static str),
    /// Verified by bridge tests and an iOS XCUITest.
    Both { bridge: &'static [&'static str], ui_test: &'static str },
    /// Must name tests registered in this Rust test binary.
    Rust(&'static [&'static str]),
    /// Preference logic covered by `ios/Tests/DevicePreferencesTests.swift`.
    DevicePreferences,
    /// No automated check of this UIKit interaction; verify it in the app.
    Manual,
}

macro_rules! rust_tests {
    ($(crate::$first:ident $(::$part:ident)*),+ $(,)?) => {
        &[$(concat!(stringify!($first) $(, "::", stringify!($part))*)),+]
    };
}

enum MobileStatus {
    Supported { proof: Proof, note: &'static str },
    Deferred { gap: &'static str },
    PlatformDifferent { reason: &'static str },
}

fn mobile_status(cap: Capability) -> MobileStatus {
    use MobileStatus::*;
    match cap {
        // Conversation & Turn Control
        Capability::Prompt => Supported {
            proof: Proof::Both {
                bridge: rust_tests![crate::wire::tests::prompt_is_sent_once_and_receipted],
                ui_test: "ConversationFlowUITests.testNotesConversation",
            },
            note: "Send text and up to 4 image/file attachments from the composer.",
        },
        Capability::QueueAndSteer => Supported {
            proof: Proof::Rust(rust_tests![
                crate::conversation::tests::a_queued_multiline_message_is_taken_back_intact_and_clear_empties_the_queue,
                crate::wire::tests::steer_follow_up_and_images_depend_on_the_turn,
            ]),
            note: "Queue follow-ups, take back newest queued draft, and steer busy turns.",
        },
        Capability::Interrupt => Supported {
            proof: Proof::Both {
                bridge: rust_tests![crate::wire::tests::interrupt_cancels_only_a_running_turn],
                ui_test: "ComposerDecisionsUITests.testBusyComposerKeepsSelectorsBelowDraft",
            },
            note: "Interrupt a running turn from the composer or hardware keyboard.",
        },
        Capability::Retry => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::retry_is_offered_after_a_failed_or_aborted_turn_and_sent_as_the_agents_own_command,
            ]),
            note: "Retry an unanswered or aborted turn via `/retry` or keyboard shortcut.",
        },
        Capability::Compact => Supported {
            proof: Proof::Rust(rust_tests![crate::conversation::tests::typed_session_actions_reach_the_agent_and_show_their_outcome]),
            note: "Compact session context via `/compact`.",
        },
        Capability::ThinkingLevel => Supported {
            proof: Proof::Rust(rust_tests![crate::wire::tests::model_and_thinking_commands_need_control_and_follow_the_agents_status]),
            note: "Change thinking level from the composer selector, `/thinking`, or shortcut.",
        },
        Capability::ModelSwitch => Supported {
            proof: Proof::Rust(rust_tests![crate::demo::tests::sample_lists_every_model_and_command_and_switches_mode]),
            note: "Search the model catalogue and switch models in the model sheet or via `/model`.",
        },
        Capability::ModelRoleSwitch => Supported {
            proof: Proof::Rust(rust_tests![
                crate::capability::model_role_slash_dispatches_the_role_to_the_session,
                crate::settings_models::tests::sample_role_edits_read_back_and_the_host_refuses_bad_ones,
            ]),
            note: "Configure `@role` in Settings > Models and switch via `/model @role`.",
        },
        Capability::Modes => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::a_mode_is_the_agents_own_command_and_waits_for_an_idle_turn,
                crate::demo::tests::sample_lists_every_model_and_command_and_switches_mode,
            ]),
            note: "Run host-expanded modes from the command sheet and exit active modes.",
        },
        Capability::SkillsAndPrompts => Supported {
            proof: Proof::Rust(rust_tests![
                crate::context_inspection::tests::sample_inspection_reports_metadata_and_only_changes_reviewed_directories,
                crate::conversation::tests::older_history_commands_models_and_artifacts_work_over_ssh_against_what_the_agent_says,
            ]),
            note: "Inspect host skills and plugins and invoke custom prompts via slash commands.",
        },
        Capability::RunHostShell => Supported {
            proof: Proof::Rust(rust_tests![crate::wire::tests::typed_bang_runs_bash_but_literal_and_multiline_bang_send_prompts]),
            note: "Typed single-line `!cmd` includes shell output; `!!cmd` leaves it out. Pasted commands are messages.",
        },
        Capability::ReviewModelHandoff => Deferred {
            gap: "Plan review sends `model: None` and omits the handoff model picker and context-fill warning.",
        },
        Capability::PlanEntryModelChoice => {
            Deferred { gap: "Entering plan mode does not offer per-role model overrides (`entry_models`)." }
        }
        Capability::DraftAndHistoryPersistence => Deferred {
            gap: "Unsent drafts and attachments survive app termination; prompt history stays in memory and does not.",
        },

        // Transcript & Inspection
        Capability::TranscriptFolding => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Folded tool cards with real input/output, compact JSON and configurable work detail.",
        },
        Capability::ThinkingVisibility => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Toggle thinking visibility per conversation and in Transcript & Status settings.",
        },
        Capability::CopyAndQuote => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Multi-block Select, Copy and Quote into the composer draft.",
        },
        Capability::ReplyPicker => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testQuoteSelectedReplyText"),
            note: "Long-press a word in a reply, adjust the selection handles, then choose Copy or Quote.",
        },
        Capability::ConversationFind => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Find across conversation blocks (`⌘F` or toolbar).",
        },
        Capability::SubagentTranscript => Supported {
            proof: Proof::Rust(rust_tests![crate::wire::tests::observer_reads_a_child_by_job_identity_and_gets_later_model_updates]),
            note: "Inspect bounded child subagent transcripts with live model info (plain-text rows).",
        },
        Capability::ToolDiffColoring => Supported {
            proof: Proof::Rust(rust_tests![crate::tools::tests::an_edit_is_named_by_its_file_not_its_syntax_and_shows_its_diff]),
            note: "Expanded change tool cards color added and removed lines and retain their `+` and `-` markers.",
        },
        Capability::SyntaxHighlighting => Supported {
            proof: Proof::Rust(rust_tests![
                crate::highlight::tests::ranges_count_utf16_units_past_emoji_accents_and_tabs,
                crate::highlight::tests::a_file_read_is_coloured_by_extension_around_its_line_numbers,
                crate::highlight::tests::unknown_languages_and_oversized_text_stay_plain,
            ]),
            note: "Highlight tagged code fences and successful file-read output by extension; unsupported languages and text over 64 KiB stay plain.",
        },
        Capability::PromptImageQuickLook => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testPromptImageOpensFromTranscript"),
            note: "Quick Look for prompt images and downloaded host files (`QLPreviewController`).",
        },
        Capability::ToolOutputQuickLook => Supported {
            proof: Proof::Rust(rust_tests![
                crate::tools::tests::only_a_finished_file_tool_offers_its_file,
                crate::download::tests::the_sample_host_round_trips_text_and_refuses_what_is_not_a_file,
            ]),
            note: "Long-press a tool card for Preview Output (retained text) or Quick Look on its host file (up to 5 MiB).",
        },

        // Approvals, Asks & Plans
        Capability::ApprovalDecision => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::approval_is_offered_answered_once_and_cleared_on_answered,
                crate::wire::tests::deny_sends_a_plain_denial,
            ]),
            note: "Read full approval previews and allow or deny inline.",
        },
        Capability::ApprovalInlineRuleScoping => Deferred {
            gap: "No inline rule widening/persistence at approval time; edit rules in Settings > Permissions.",
        },
        Capability::AskQuestion => Supported {
            proof: Proof::Both {
                bridge: rust_tests![
                    crate::wire::tests::an_ask_is_shown_answered_once_and_validated,
                    crate::demo::tests::sample_lists_every_model_and_command_and_switches_mode,
                ],
                ui_test: "ComposerFlowUITests.testDockAnswerFieldAndComposerShareTheKeyboard",
            },
            note: "Answer structured single and multi-question asks in-line or in a sheet.",
        },
        Capability::AskStepBack => {
            Deferred { gap: "No step-back control to revisit an earlier question in a sequential ask." }
        }
        Capability::PlanReviewAndApprove => Supported {
            proof: Proof::Rust(rust_tests![crate::wire::tests::a_review_shows_the_whole_plan_and_decides_by_action]),
            note: "Open full plan reviews and approve, refine, park or reject.",
        },
        Capability::ParkedPlansAndDeliver => Supported {
            proof: Proof::Rust(rust_tests![
                crate::plans::tests::a_saved_refinement_reopens_from_the_list_and_approval_removes_only_that_plan,
                crate::demo::scenarios::plans::tests::sample_delivery_reports_its_worktree_without_changing_the_session_directory,
            ]),
            note: "Browse, refine and approve parked plans and run `/deliver` with confirmation.",
        },
        Capability::ProjectMcpTrustOffer => Deferred { gap: "No project MCP trust-on-connect prompt." },

        // Supervision, Jobs & Terminal
        Capability::BackgroundJobsInspectAndStop => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::todo_and_job_output_follow_the_agent_and_a_job_can_be_stopped,
                crate::demo::tests::sample_tracks_a_background_job_that_outlives_its_turn,
            ]),
            note: "Compact job disclosure, live durations, retained output and stopping a job.",
        },
        Capability::KillAllJobs => Deferred { gap: "Jobs must be stopped individually; no stop-all-jobs action." },
        Capability::TodoProgress => Supported {
            proof: Proof::Rust(rust_tests![crate::wire::tests::todo_and_job_output_follow_the_agent_and_a_job_can_be_stopped]),
            note: "Inspect live todo progress from the conversation progress sheet.",
        },
        Capability::InteractivePtyTerminal => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::pty::a_terminal_shows_output_and_sends_input_resizes_and_keys_to_the_request,
                crate::wire::tests::pty::close_kills_the_command_and_the_end_of_its_call_closes_the_terminal,
            ]),
            note: "Native PTY screen with accessory key row, hardware keys, resize and confirmed close.",
        },
        Capability::PtyScrollback => Deferred { gap: "Interactive PTY view has no scrollback or mouse input." },
        Capability::UsageInspection => Supported {
            proof: Proof::UiTest("ReviewFeedbackUITests.testUsageAndFilePreview"),
            note: "Inspect profile costs, tokens and provider limits via `/usage` or the inspector.",
        },
        Capability::UsageFilterAndRange => Supported {
            proof: Proof::UiTest("ReviewFeedbackUITests.testUsageAndFilePreview"),
            note: "Switch between Limits, Cost and Tokens tabs and 24h, 7d, 30d and 90d rolling ranges in the usage view.",
        },

        // Sessions & Hosts
        Capability::StartAttachDetachStop => Supported {
            proof: Proof::Rust(rust_tests![
                crate::lifecycle::tests::a_stopped_sample_agent_moves_to_recent_and_resumes_and_a_refused_restart_keeps_the_agent,
                crate::demo::tests::a_sample_launch_applies_options_before_attaching_and_refuses_an_observer,
            ]),
            note: "Start, attach, observe, detach, restart and explicitly stop host agents.",
        },
        Capability::SessionArchiveAndResume => Supported {
            proof: Proof::Rust(rust_tests![crate::lifecycle::tests::the_sample_archive_finds_and_resumes_a_session_older_than_the_first_page]),
            note: "Search and resume from the profile-wide session archive.",
        },
        Capability::SessionRenameForkRewind => Supported {
            proof: Proof::Rust(rust_tests![
                crate::wire::tests::rename_is_sent_by_the_controller_only,
                crate::demo::tests::sample_fork_reconnects_to_the_copy_and_the_original_can_still_be_resumed,
                crate::branch::tests::rewinding_before_a_prompt_returns_it_as_a_draft_and_drops_the_reply,
            ]),
            note: "Rename via `/rename`, fork via `/fork` and rewind with confirmation via `/rewind`.",
        },
        Capability::SessionMove => Supported {
            proof: Proof::Rust(rust_tests![
                crate::session_move::tests::an_idle_session_moves_through_this_device_and_the_source_is_archived,
                crate::session_move::tests::a_destination_that_refuses_the_install_leaves_the_source_running_again,
            ]),
            note: "Move an idle session between saved SSH connections through this device.",
        },
        Capability::ScheduledPrompts => Supported {
            proof: Proof::Rust(rust_tests![crate::schedule::tests::sample_schedule_edits_are_scoped_to_the_active_agent]),
            note: "Create, edit, pause, resume and remove scheduled prompts via `/schedule`.",
        },
        Capability::MultipleHostsAndProfiles => Supported {
            proof: Proof::Rust(rust_tests![
                crate::ssh::tests::commands_are_quoted_and_profile_scoped,
                crate::ssh::tests::a_wrong_pin_is_refused_and_named,
            ]),
            note: "Connect directly over SSH to multiple saved hosts and mu profiles.",
        },
        Capability::HostMuUpdate => Supported {
            proof: Proof::Rust(rust_tests![
                crate::ssh::tests::host_update_runs_only_the_fixed_profile_commands_and_reports_busy_and_waiting_agents,
                crate::demo::tests::sample_software_updates_install_runtimes_and_mu_and_restart_stale_agents,
            ]),
            note: "Check and install `mu` and CLI runtime (Claude Code, Codex, Antigravity) updates on the connected host from Agents.",
        },
        Capability::ForceTakeover => {
            Deferred { gap: "No forced takeover (`jobs.take`) of a session controlled by another client." }
        }
        Capability::SecondHopRemoteAgents => PlatformDifferent {
            reason: "Mobile connects directly over SSH to saved hosts; Settings > Remotes edits `[remote.NAME]` config without second-hop agent listing.",
        },

        // Files & Changes
        Capability::WorkingTreeAndBranchDiff => Supported {
            proof: Proof::Rust(rust_tests![
                crate::demo::tests::answering_changes_the_shared_review_but_not_a_fresh_sample,
                crate::inspect::tests::diff_lines_carry_kinds_and_line_numbers,
            ]),
            note: "Inspect working-tree and branch diffs and quote line ranges into the draft.",
        },
        Capability::FileBrowserAndPreview => Supported {
            proof: Proof::Both {
                bridge: rust_tests![crate::inspect::tests::files_decode_as_text_unless_binary_or_corrupt],
                ui_test: "ReviewFeedbackUITests.testUsageAndFilePreview",
            },
            note: "Browse host folders and preview bounded host files.",
        },
        Capability::FileUploadAndDownload => Supported {
            proof: Proof::Rust(rust_tests![
                crate::upload::tests::an_uploaded_file_lists_and_reads_back,
                crate::upload::tests::an_existing_name_is_refused_then_kept_alongside,
                crate::download::tests::the_sample_host_round_trips_text_and_refuses_what_is_not_a_file,
            ]),
            note: "Upload photos/files up to 4 MiB and download/share/Quick Look host files up to 5 MiB.",
        },

        // GitHub Pull Requests
        Capability::PullRequestListAndInspect => Supported {
            proof: Proof::Rust(rust_tests![
                crate::github::tests::feeds_list_the_viewers_pull_requests_and_the_ones_waiting_for_them,
                crate::github::tests::a_pull_request_shows_its_checks_reviews_threads_and_commits,
            ]),
            note: "On wire 48 or later, browse PR feeds and search, and inspect checks, reviews, threads, commits and whole-PR diffs.",
        },
        Capability::PullRequestCommentAndReview => Supported {
            proof: Proof::Rust(rust_tests![crate::github::tests::a_write_changes_nothing_until_it_is_confirmed_and_then_only_the_sample_state]),
            note: "On wire 48 or later, comment on conversations or diff lines, reply to or resolve threads, and submit reviews with host confirmation.",
        },
        Capability::PullRequestLinkedInSession => Supported {
            proof: Proof::Rust(rust_tests![crate::demo::tests::sample_links_the_same_pull_requests_in_the_live_list_and_session]),
            note: "Tap the linked GitHub PR number by the session status; touch and hold for other links, if any.",
        },
        Capability::PullRequestMergeAndStack => Supported {
            proof: Proof::Rust(rust_tests![
                crate::github::tests::managing_writes_show_after_a_refresh,
                crate::github::tests::a_stack_merges_together,
            ]),
            note: "On wire 49 or later, merge or enqueue, manage auto-merge and branches, merge stacks bottom first, or ask the session's agent to rebase a stack.",
        },
        Capability::PullRequestLifecycleEdit => Supported {
            proof: Proof::Rust(rust_tests![
                crate::github::tests::a_closed_pull_request_can_be_reopened,
                crate::github::tests::managing_writes_show_after_a_refresh,
            ]),
            note: "On wire 49 or later, close or reopen, convert to draft or mark ready, and edit the title and description when permitted.",
        },
        Capability::PullRequestCommentEditDelete => Supported {
            proof: Proof::Rust(rust_tests![crate::github::tests::managing_writes_show_after_a_refresh]),
            note: "On wire 49 or later, edit or delete eligible conversation comments and your pending line comments.",
        },
        Capability::PullRequestDismissReview => Supported {
            proof: Proof::Rust(rust_tests![crate::github::tests::managing_writes_show_after_a_refresh]),
            note: "On wire 49 or later, tap an eligible review, give a reason and confirm dismissal.",
        },
        Capability::PullRequestCheckLogsAndRerun => Supported {
            proof: Proof::Rust(rust_tests![
                crate::github::tests::a_pull_request_says_what_can_be_done_with_it,
                crate::github::tests::managing_writes_show_after_a_refresh,
            ]),
            note: "On wire 49 or later, search or copy log tails for failed or cancelled GitHub Actions jobs and re-run failed checks with write access.",
        },
        Capability::PullRequestDiffNavigationAndViewed => Supported {
            proof: Proof::Rust(rust_tests![
                crate::github::tests::a_diff_can_be_scoped_and_files_marked_viewed,
                crate::github::view::tests::whitespace_only_edits_keep_their_line_numbers_and_leave_real_edits,
                crate::github::view::tests::two_columns_pair_each_removed_line_with_an_added_one,
            ]),
            note: "Find across files, jump between threads, hide whitespace and compare side by side on wide iPad; scoped diffs and viewed marks need wire 49.",
        },
        Capability::PullRequestPagination => Supported {
            proof: Proof::Rust(rust_tests![crate::github::tests::feeds_list_the_viewers_pull_requests_and_the_ones_waiting_for_them]),
            note: "On wire 49 or later, scrolling to the end of a PR feed or search loads the next page when available.",
        },

        // Settings & Notifications
        Capability::AccountsAndAuth => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_accounts::tests::the_sample_gateway_lists_providers_and_pushes_link_prompts_and_completion,
                crate::settings_accounts::tests::a_key_is_checked_then_saved_and_reads_back_with_the_hosts_wording,
                crate::settings_accounts::tests::a_custom_endpoint_is_added_checked_and_saved_with_the_hosts_answers,
                crate::settings_accounts::tests::the_chatgpt_sign_in_pushes_its_steps_then_saves_and_signs_out_with_consequences,
            ]),
            note: "Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway sign-in.",
        },
        Capability::ModelsAndRolesConfig => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_models::tests::sample_role_edits_read_back_and_the_host_refuses_bad_ones,
                crate::settings_models::tests::sample_sets_switch_create_rename_and_delete_with_the_hosts_refusals,
                crate::settings_models::tests::sample_import_lists_what_would_be_copied_and_runs_once,
                crate::settings_models::tests::sample_refresh_reports_failures_in_the_hosts_words,
            ]),
            note: "Manage model roles, failover chains, import/refresh and model sets.",
        },
        Capability::WebSearchConfig => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_web::tests::settings_web_requires_explicit_approval_and_off_clears_it,
                crate::settings_web::tests::settings_web_uses_the_same_stored_credentials_as_accounts,
            ]),
            note: "Configure web search backend and keys.",
        },
        Capability::McpConfig => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_mcp::tests::writes_and_imports_read_back_but_definition_details_stay_on_the_host,
                crate::settings_mcp::tests::login_shows_only_its_own_https_link_and_applies_the_credential_after_done,
            ]),
            note: "Import, add, edit, remove, test and OAuth sign-in for MCP servers.",
        },
        Capability::MemoryConfig => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_memory::tests::memory_files_and_configuration_read_back_in_the_same_workspace,
                crate::settings_memory::tests::memory_history_revert_adds_a_commit_and_restores_the_file,
            ]),
            note: "Edit memory files and profile settings, inspect patches and revert commits.",
        },
        Capability::PermissionsConfig => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_permissions::tests::settings_permissions_slash_uses_the_live_mode_not_the_default,
                crate::settings_permissions::tests::the_defaults_rules_and_grants_read_back_after_each_write,
            ]),
            note: "Configure defaults, rules, grants and current session permission mode.",
        },
        Capability::DependenciesAndAgentDefaults => Supported {
            proof: Proof::Rust(rust_tests![
                crate::settings_dependencies::tests::dependency_check_plan_run_and_read_back_host_settings,
                crate::settings_agent::tests::agent_defaults_follow_the_opened_scope_and_survive_reopening,
            ]),
            note: "Manage host dependencies and agent defaults (idle stop, approval timeout, compaction).",
        },
        Capability::DiagnosticsAndConfigView => Supported {
            proof: Proof::Rust(rust_tests![
                crate::diagnostics::tests::diagnostics_name_the_host_its_findings_and_whether_github_is_reachable,
                crate::diagnostics::tests::a_hidden_configuration_value_arrives_as_hidden_with_no_text,
            ]),
            note: "Inspect host diagnostics, suggested fixes, GitHub reachability and redacted `config.toml`.",
        },
        Capability::AppearanceAndTextSize => Supported {
            proof: Proof::DevicePreferences,
            note: "System/Light/Dark/Tokyo Night/Custom appearance and 3 text-size steps saved on device.",
        },
        Capability::HardwareShortcuts => Supported {
            proof: Proof::Manual,
            note: "Hardware keyboard shortcuts with collision-checked rebinding and reset.",
        },
        Capability::ForegroundNotifications => Supported {
            proof: Proof::DevicePreferences,
            note: "In-app banners and haptics when agents wait or finish a turn.",
        },
        Capability::BackgroundPushNotifications => Deferred {
            gap: "No OS push notifications while backgrounded, and no toggles for turn-failed, job-done or sealed-agent-locked.",
        },

        // Workspace
        Capability::MultiSessionWorkspace => Supported {
            proof: Proof::UiTest("TabletWorkspaceUITests.testSwitchTypingBetweenTwoVisibleSessions"),
            note: "Wide iPad (>=704 pt) supports sidebar plus two sessions or a side inspector; single scene.",
        },
    }
}

#[test]
fn model_role_slash_dispatches_the_role_to_the_session() {
    use crate::{MobileClient, Session, wire::Action};
    use tokio::sync::{mpsc, watch};

    let client = MobileClient::new().unwrap();
    let (_state, view) = watch::channel(crate::Snapshot { ready: true, control: true, ..Default::default() });
    let (input, mut actions) = mpsc::channel(1);
    let task = client.runtime.spawn(std::future::pending());
    client.state.lock().unwrap().session = Some(Session { task, input, view });
    client.run_slash("/model @review".into(), String::new()).unwrap();
    assert!(matches!(actions.try_recv().unwrap(), Action::SetModel(role) if role == "@review"));
}

/// Exhaustive compile-time guard over `mu_base::events::Command`: adding a new host command
/// requires classifying whether mobile exposes it or explicitly defers it.
#[allow(dead_code)]
fn classify_wire_command(cmd: &Command) -> &'static str {
    match cmd {
        Command::Prompt(_)
        | Command::Retry
        | Command::EnsureSession
        | Command::SetModel(_)
        | Command::RefreshModel
        | Command::RefreshStatus
        | Command::SetThinking(_)
        | Command::CycleThinking
        | Command::SetPermissionMode(_)
        | Command::SetCwd(_)
        | Command::NewSession
        | Command::Compact(_)
        | Command::SetContextLimit(_)
        | Command::Mode { .. }
        | Command::ExitMode
        | Command::Resume(_)
        | Command::Fork
        | Command::Handoff
        | Command::ListRewind
        | Command::Rewind(_)
        | Command::Rename(_)
        | Command::RefreshTools
        | Command::ReloadContext
        | Command::ReloadConfig
        | Command::Exit
        | Command::ListPlans
        | Command::OpenPlan(_)
        | Command::Deliver(_)
        | Command::StartPlan { .. }
        | Command::RefinePlan { .. }
        | Command::Steer(_)
        | Command::Interrupt(_)
        | Command::FollowUp(_)
        | Command::PopQueue
        | Command::TakeNewestQueued(_)
        | Command::AcceptQueuedDraft(_)
        | Command::Cancel
        | Command::Withdraw
        | Command::RestartRequest
        | Command::Stop
        | Command::Bash { .. }
        | Command::From { .. }
        | Command::Presence(_) => "supported",
        Command::Review(_) => "adapted: Changes inspector + plan review",
        // Never on the wire.
        Command::Lifecycle(_) | Command::Attention(_) | Command::Claim(_) | Command::Submit(_) => "in-process",
        Command::KillJobs(Some(_)) => "supported",
        Command::KillJobs(None) => "deferred: KillAllJobs",
    }
}

pub(crate) fn ui_test_methods() -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    for subdir in ["../UITests", "../UnitTests"] {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(subdir);
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "swift") {
                continue;
            }
            let file = path.file_stem().unwrap().to_str().unwrap();
            for line in fs::read_to_string(&path).unwrap().lines() {
                let mut words = line.split_whitespace().peekable();
                while matches!(words.peek(), Some(&"@objc" | &"override" | &"private" | &"static" | &"final")) {
                    words.next();
                }
                if matches!(words.next(), Some("func"))
                    && let Some(word) = words.next()
                {
                    let name = word.split(['(', ':', '<']).next().unwrap();
                    if name.starts_with("test") {
                        methods.insert(format!("{file}.{name}"));
                    }
                }
            }
        }
    }
    methods
}

fn rust_test_methods() -> BTreeSet<String> {
    let listing = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--list", "--format", "terse"])
        .output()
        .expect("list registered Rust tests");
    assert!(listing.status.success(), "{}", String::from_utf8_lossy(&listing.stderr));
    String::from_utf8(listing.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_suffix(": test").map(String::from))
        .collect()
}

const PARITY_DOC_HEADER: &str = "\
# Desktop capabilities on iPhone and iPad

Compare the [desktop guide](../desktop-app.md). This document is generated from and verified against \
[`crates/mu-front/src/capability.rs`](../../crates/mu-front/src/capability.rs) and \
[`ios/rust/src/capability.rs`](../../ios/rust/src/capability.rs); any drift fails `cargo test --manifest-path ios/rust/Cargo.toml --lib`.

- **Supported**: an `ios/UITests` journey covers part of the capability.
- **Supported (bridge tests)**: Rust tests cover the underlying logic, not the UIKit interactions.
- **Supported (preference tests)**: [Swift tests](../../ios/Tests/DevicePreferencesTests.swift) cover defaults, persistence and preference logic, not the UIKit presentation.
- **Supported (manual check)**: check this UIKit behavior in the app; no automated test covers it.
- **Deferred**: genuine capability gap, ratcheted by `MAX_DEFERRED` so it cannot grow silently.
- **Platform-different**: intentional architectural difference rather than a missing capability.

For the low-level desktop action registry inventory, see [ios-actions.md](ios-actions.md).";

fn rendered_parity_doc() -> String {
    render_parity_doc(PARITY_DOC_HEADER, |cap| match mobile_status(cap) {
        MobileStatus::Supported { proof, note } => {
            let status = match proof {
                Proof::UiTest(_) | Proof::Both { .. } => "Supported",
                Proof::Rust(_) => "Supported (bridge tests)",
                Proof::DevicePreferences => "Supported (preference tests)",
                Proof::Manual => "Supported (manual check)",
            };
            (status, note)
        }
        MobileStatus::Deferred { gap } => ("Deferred", gap),
        MobileStatus::PlatformDifferent { reason } => ("Platform-different", reason),
    })
}

fn validate_contract(
    status_fn: impl Fn(Capability) -> MobileStatus,
    ui_tests: &BTreeSet<String>,
    rust_tests: &BTreeSet<String>,
    max_deferred: usize,
) -> Result<usize, Vec<String>> {
    let mut errors = Vec::new();
    let mut deferred = Vec::new();
    for &cap in Capability::ALL {
        match status_fn(cap) {
            MobileStatus::Supported { proof, note } => {
                if note.split_whitespace().count() < 4 {
                    errors.push(format!("{}: note too short", cap.id()));
                }
                let (bridge, ui_test) = match proof {
                    Proof::UiTest(name) => (None, Some(name)),
                    Proof::Both { bridge, ui_test } => (Some(bridge), Some(ui_test)),
                    Proof::Rust(tests) => (Some(tests), None),
                    Proof::DevicePreferences | Proof::Manual => (None, None),
                };
                if let Some(tests) = bridge {
                    if tests.is_empty() {
                        errors.push(format!("{}: names no Rust test", cap.id()));
                    }
                    for &name in tests {
                        if !rust_tests.contains(name) {
                            errors.push(format!("{}: missing Rust test `{name}`", cap.id()));
                        }
                    }
                }
                if let Some(name) = ui_test
                    && !ui_tests.contains(name)
                {
                    errors.push(format!("{}: missing UITest `{name}`", cap.id()));
                }
            }
            MobileStatus::Deferred { gap } => {
                if gap.split_whitespace().count() < 4 {
                    errors.push(format!("{}: deferred gap description too short", cap.id()));
                }
                deferred.push(cap.id());
            }
            MobileStatus::PlatformDifferent { reason } => {
                if reason.split_whitespace().count() < 4 {
                    errors.push(format!("{}: platform-different reason too short", cap.id()));
                }
            }
        }
    }
    if deferred.len() > max_deferred {
        errors.push(format!(
            "deferred capability ratchet tripped: {} > MAX_DEFERRED ({}); deferred: {}",
            deferred.len(),
            max_deferred,
            deferred.join(", ")
        ));
    } else if deferred.len() < max_deferred {
        errors.push(format!(
            "deferred capabilities shrank to {} (< MAX_DEFERRED {}); lower MAX_DEFERRED to lock in the improvement",
            deferred.len(),
            max_deferred
        ));
    }
    if errors.is_empty() { Ok(deferred.len()) } else { Err(errors) }
}

#[test]
fn supported_capabilities_have_valid_proofs_and_ratchet_holds() {
    if let Err(errors) = validate_contract(mobile_status, &ui_test_methods(), &rust_test_methods(), MAX_DEFERRED) {
        panic!("Capability parity contract failed:\n{}", errors.join("\n"));
    }
}

#[test]
fn all_mu_front_builtin_commands_are_accounted_for() {
    let suggestions = crate::conversation::builtin_suggestions();
    for required in ["retry", "compact", "thinking", "model", "permissions", "rename", "fork", "rewind", "schedule"] {
        assert!(
            suggestions.iter().any(|s| s.name == required && s.available),
            "/{required} should be available on mobile"
        );
    }
    let mut unavailable = Vec::new();
    for cmd in &COMMANDS {
        let s = suggestions
            .iter()
            .find(|s| s.name == cmd.name)
            .unwrap_or_else(|| panic!("mu_front built-in /{} missing from mobile builtin_suggestions()", cmd.name));
        if !s.available {
            assert!(
                !s.note.contains("use a desktop or terminal client"),
                "/{} uses a generic fallback note; give specific mobile guidance or implement it",
                cmd.name
            );
            unavailable.push(cmd.name);
        }
    }
    assert_eq!(
        unavailable.len(),
        MAX_UNAVAILABLE_SLASH_COMMANDS,
        "unavailable slash-command ratchet mismatch (got {:?}); update MAX_UNAVAILABLE_SLASH_COMMANDS only when closing a gap",
        unavailable
    );
}

#[test]
fn parity_doc_matches_capability_contract() {
    let expected = rendered_parity_doc();
    let actual = include_str!("../../../docs/design/ios-parity.md");
    assert_eq!(actual, expected, "docs/design/ios-parity.md is out of sync with ios/rust/src/capability.rs");
}

#[test]
fn ratchet_and_missing_proofs_fail_closed() {
    let ui_tests = ui_test_methods();
    let rust_tests = rust_test_methods();
    let err = validate_contract(mobile_status, &ui_tests, &rust_tests, MAX_DEFERRED - 1).unwrap_err();
    assert!(
        err.iter().any(|e| e.contains("deferred capability ratchet tripped")),
        "expected ratchet failure, got: {err:?}"
    );

    let err = validate_contract(
        |cap| match cap {
            Capability::Prompt => MobileStatus::Supported {
                proof: Proof::UiTest("NonExistentUITests.testFake"),
                note: "Fake proof for negative test.",
            },
            Capability::Retry => {
                MobileStatus::Supported { proof: Proof::Rust(&[]), note: "Empty proof for negative test." }
            }
            Capability::Compact => MobileStatus::Supported {
                proof: Proof::Rust(rust_tests![crate::capability::not_a_real_test]),
                note: "Missing proof for negative test.",
            },
            other => mobile_status(other),
        },
        &ui_tests,
        &rust_tests,
        MAX_DEFERRED,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|e| e.contains("missing UITest `NonExistentUITests.testFake`")),
        "expected missing UITest failure, got: {err:?}"
    );
    assert!(err.iter().any(|e| e.contains("names no Rust test")), "expected empty proof failure, got: {err:?}");
    assert!(err.iter().any(|e| e.contains("missing Rust test `capability::not_a_real_test`")), "{err:?}");
}
