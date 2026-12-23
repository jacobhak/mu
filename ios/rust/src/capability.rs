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
    /// Verified by both an executable Rust bridge conformance test and an iOS XCUITest.
    Both { bridge: fn(), ui_test: &'static str },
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
                bridge: prove_prompt_and_commands,
                ui_test: "ConversationFlowUITests.testNotesConversation",
            },
            note: "Send text and up to 4 image/file attachments from the composer.",
        },
        Capability::QueueAndSteer => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testQueueSteerAndMultilineEditor"),
            note: "Queue follow-ups, take back newest queued draft, and steer busy turns.",
        },
        Capability::Interrupt => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testBusyComposerKeepsSelectorsBelowDraft"),
            note: "Interrupt a running turn from the composer or hardware keyboard.",
        },
        Capability::Retry => Supported {
            proof: Proof::Both {
                bridge: prove_prompt_and_commands,
                ui_test: "ComposerDecisionsUITests.testSessionDetailsAndTypedSessionActions",
            },
            note: "Retry an unanswered or aborted turn via `/retry` or keyboard shortcut.",
        },
        Capability::Compact => Supported {
            proof: Proof::Both {
                bridge: prove_prompt_and_commands,
                ui_test: "ComposerDecisionsUITests.testSessionDetailsAndTypedSessionActions",
            },
            note: "Compact session context via `/compact`.",
        },
        Capability::ThinkingLevel => Supported {
            proof: Proof::Both {
                bridge: prove_prompt_and_commands,
                ui_test: "ComposerDecisionsUITests.testComposerSelectorsSitUnderAnAlignedDraft",
            },
            note: "Change thinking level from the composer selector, `/thinking`, or shortcut.",
        },
        Capability::ModelSwitch => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testModelSheetSearchesTheWholeCatalogueAndSwitches"),
            note: "Search the model catalogue and switch models in the model sheet or via `/model`.",
        },
        Capability::ModelRoleSwitch => Supported {
            proof: Proof::Both {
                bridge: prove_model_role_command,
                ui_test: "SettingsModelsUITests.testAssignAndClearRoleModels",
            },
            note: "Configure `@role` in Settings > Models and switch via `/model @role`.",
        },
        Capability::Modes => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testCommandSheetRunsAModeAndLeavesIt"),
            note: "Run host-expanded modes from the command sheet and exit active modes.",
        },
        Capability::SkillsAndPrompts => Supported {
            proof: Proof::UiTest("ContextInspectionUITests.testSkillsAndPluginsShowHostReportsWithoutRunningThem"),
            note: "Inspect host skills and plugins and invoke custom prompts via slash commands.",
        },
        Capability::RunHostShell => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testTypedBangRunsOnTheHost"),
            note: "Typed single-line `!cmd` includes shell output; `!!cmd` leaves it out. Pasted commands are messages.",
        },
        Capability::ReviewModelHandoff => Deferred {
            gap: "Plan review sends `model: None` and omits the handoff model picker and context-fill warning.",
        },
        Capability::PlanEntryModelChoice => {
            Deferred { gap: "Entering plan mode does not offer per-role model overrides (`entry_models`)." }
        }
        Capability::DraftAndHistoryPersistence => Deferred {
            gap: "Unsent drafts, attachments and prompt history stay in memory and do not survive app termination.",
        },

        // Transcript & Inspection
        Capability::TranscriptFolding => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Folded tool cards with real input/output, compact JSON and configurable work detail.",
        },
        Capability::ThinkingVisibility => Supported {
            proof: Proof::UiTest(
                "SettingsDeviceUITests.testTranscriptDefaultsUpdateAnOpenConversationAndSurviveRelaunch",
            ),
            note: "Toggle thinking visibility per conversation and in Transcript & Status settings.",
        },
        Capability::CopyAndQuote => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testNotesConversation"),
            note: "Multi-block Select, Copy and Quote into the composer draft.",
        },
        Capability::ReplyPicker => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testSelectingAReplyInTheSheetQuotesItIntoTheDraft"),
            note: "Use Select Text… to copy or quote a continuous range across prose and code within one assistant reply using native selection handles.",
        },
        Capability::ConversationFind => Supported {
            proof: Proof::UiTest("SettingsDeviceUITests.testHardwareShortcutCanBeReassignedAndUsedAfterRelaunch"),
            note: "Find across conversation blocks (`⌘F` or toolbar).",
        },
        Capability::SubagentTranscript => Supported {
            proof: Proof::UiTest(
                "SupervisionUITests.testReadsChildTranscriptWithLiveModelChangeAndLongRetainedJobOutput",
            ),
            note: "Inspect bounded child subagent transcripts with live model info (plain-text rows).",
        },
        Capability::ToolDiffColoring => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testEditDiffKeepsItsMarkersInTheToolCard"),
            note: "Expanded change tool cards color added and removed lines and retain their `+` and `-` markers.",
        },
        Capability::SyntaxHighlighting => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testTranscriptContentInLightDarkAndCustom"),
            note: "Highlight tagged code fences and successful file-read output by extension; unsupported languages and text over 64 KiB stay plain.",
        },
        Capability::PromptImageQuickLook => Supported {
            proof: Proof::UiTest("ConversationFlowUITests.testPromptImageOpensFromTranscript"),
            note: "Quick Look for prompt images and downloaded host files (`QLPreviewController`).",
        },
        Capability::ToolOutputQuickLook => Supported {
            proof: Proof::UiTest("TranscriptContentUITests.testQuickLookOpensFromAToolCard"),
            note: "Long-press a tool card for Preview Output (retained text) or Quick Look on its host file (up to 5 MiB).",
        },

        // Approvals, Asks & Plans
        Capability::ApprovalDecision => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testLongApprovalIsReadInFullAndAllowed"),
            note: "Read full approval previews and allow or deny inline.",
        },
        Capability::ApprovalInlineRuleScoping => Deferred {
            gap: "No inline rule widening/persistence at approval time; edit rules in Settings > Permissions.",
        },
        Capability::AskQuestion => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testSeveralQuestionsAreAnsweredInTheirOwnSheet"),
            note: "Answer structured single and multi-question asks in-line or in a sheet.",
        },
        Capability::AskStepBack => {
            Deferred { gap: "No step-back control to revisit an earlier question in a sequential ask." }
        }
        Capability::PlanReviewAndApprove => Supported {
            proof: Proof::UiTest("ComposerDecisionsUITests.testPlanReviewOpensInFullAndApproves"),
            note: "Open full plan reviews and approve, refine, park or reject.",
        },
        Capability::ParkedPlansAndDeliver => Supported {
            proof: Proof::UiTest("PlansUITests.testParkedPlanCanBeRefinedSavedReopenedAndApproved"),
            note: "Browse, refine and approve parked plans and run `/deliver` with confirmation.",
        },
        Capability::ProjectMcpTrustOffer => Deferred { gap: "No project MCP trust-on-connect prompt." },

        // Supervision, Jobs & Terminal
        Capability::BackgroundJobsInspectAndStop => Supported {
            proof: Proof::UiTest("SupervisionUITests.testProgressJobOutputAndStopOnAPhone"),
            note: "Compact job disclosure, live durations, retained output and stopping a job.",
        },
        Capability::KillAllJobs => Deferred { gap: "Jobs must be stopped individually; no stop-all-jobs action." },
        Capability::TodoProgress => Supported {
            proof: Proof::UiTest("SupervisionUITests.testProgressJobOutputAndStopOnAPhone"),
            note: "Inspect live todo progress from the conversation progress sheet.",
        },
        Capability::InteractivePtyTerminal => Supported {
            proof: Proof::UiTest("TerminalUITests.testTypedAndAccessoryKeysReachTheCommandAndItFinishes"),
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
            proof: Proof::UiTest("AgentLifecycleUITests.testStoppedSessionMovesToRecentAndCanBeResumed"),
            note: "Start, attach, observe, detach, restart and explicitly stop host agents.",
        },
        Capability::SessionArchiveAndResume => Supported {
            proof: Proof::UiTest("AgentLifecycleUITests.testFindsAndResumesASessionBeyondRecentHistory"),
            note: "Search and resume from the profile-wide session archive.",
        },
        Capability::SessionRenameForkRewind => Supported {
            proof: Proof::UiTest("BranchUITests.testRewindRequiresConfirmationAndReturnsThePromptToTheComposer"),
            note: "Rename via `/rename`, fork via `/fork` and rewind with confirmation via `/rewind`.",
        },
        Capability::SessionMove => Supported {
            proof: Proof::UiTest("SessionMoveUITests.testMovesAnIdleSessionToAnotherHostAndOpensItThere"),
            note: "Move an idle session between saved SSH connections through this device.",
        },
        Capability::ScheduledPrompts => Supported {
            proof: Proof::UiTest("ScheduleUITests.testScheduleCreatesEditsPausesResumesAndRemovesASamplePrompt"),
            note: "Create, edit, pause, resume and remove scheduled prompts via `/schedule`.",
        },
        Capability::MultipleHostsAndProfiles => Supported {
            proof: Proof::UiTest("ConnectionUITests.testFingerprintGuidanceAndValidation"),
            note: "Connect directly over SSH to multiple saved hosts and mu profiles.",
        },
        Capability::HostMuUpdate => Supported {
            proof: Proof::UiTest("AgentLifecycleUITests.testInstallHostUpdate"),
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
            proof: Proof::UiTest("ReviewFeedbackUITests.testQuotingChangedLinesKeepsTheDraftAndSendsNothing"),
            note: "Inspect working-tree and branch diffs and quote line ranges into the draft.",
        },
        Capability::FileBrowserAndPreview => Supported {
            proof: Proof::UiTest("ComposerFlowUITests.testDraftFolderCanBeInspectedWithoutStartingAnAgent"),
            note: "Browse host folders and preview bounded host files.",
        },
        Capability::FileUploadAndDownload => Supported {
            proof: Proof::UiTest("FileUploadUITests.testUploadedFileListsReadsBackAndDuplicateKeepsBoth"),
            note: "Upload photos/files up to 4 MiB and download/share/Quick Look host files up to 5 MiB.",
        },

        // GitHub Pull Requests
        Capability::PullRequestListAndInspect => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testDetailShowsTheFailingCheckAndTheThread"),
            note: "On wire 48 or later, browse PR feeds and search, and inspect checks, reviews, threads, commits and whole-PR diffs.",
        },
        Capability::PullRequestCommentAndReview => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testReplyToAndResolveAThread"),
            note: "On wire 48 or later, comment on conversations or diff lines, reply to or resolve threads, and submit reviews with host confirmation.",
        },
        Capability::PullRequestLinkedInSession => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testTheChipOpensTheSessionsPullRequest"),
            note: "Tap the linked GitHub PR number by the session status; touch and hold for other links, if any.",
        },
        Capability::PullRequestMergeAndStack => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testMergingDeletesTheBranch"),
            note: "On wire 49 or later, merge or enqueue, manage auto-merge and branches, merge stacks bottom first, or ask the session's agent to rebase a stack.",
        },
        Capability::PullRequestLifecycleEdit => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testClosingAndReopening"),
            note: "On wire 49 or later, close or reopen, convert to draft or mark ready, and edit the title and description when permitted.",
        },
        Capability::PullRequestCommentEditDelete => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testEditingAndDeletingAComment"),
            note: "On wire 49 or later, edit or delete eligible conversation comments and your pending line comments.",
        },
        Capability::PullRequestDismissReview => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testDismissingAReview"),
            note: "On wire 49 or later, tap an eligible review, give a reason and confirm dismissal.",
        },
        Capability::PullRequestCheckLogsAndRerun => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testReadingACheckLogAndRerunning"),
            note: "On wire 49 or later, search or copy log tails for failed or cancelled GitHub Actions jobs and re-run failed checks with write access.",
        },
        Capability::PullRequestDiffNavigationAndViewed => Supported {
            proof: Proof::UiTest("PullRequestDiffUITests.testMarkingAFileViewedCollapsesItAndMovesTheProgress"),
            note: "Find across files, jump between threads, hide whitespace and compare side by side on wide iPad; scoped diffs and viewed marks need wire 49.",
        },
        Capability::PullRequestPagination => Supported {
            proof: Proof::UiTest("PullRequestsUITests.testScrollingToTheEndLoadsTheNextPage"),
            note: "On wire 49 or later, scrolling to the end of a PR feed or search loads the next page when available.",
        },

        // Settings & Notifications
        Capability::AccountsAndAuth => Supported {
            proof: Proof::UiTest("SettingsAccountsUITests.testAccountsKeysEndpointsAndChatGPTOnTheSampleHost"),
            note: "Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway sign-in.",
        },
        Capability::ModelsAndRolesConfig => Supported {
            proof: Proof::UiTest("SettingsModelsUITests.testSetsSwitchRenameAndDeleteShowTheHostsAnswers"),
            note: "Manage model roles, failover chains, import/refresh and model sets.",
        },
        Capability::WebSearchConfig => Supported {
            proof: Proof::UiTest("SettingsWebUITests.testAddingAndRemovingASharedKeyChangesProviderReadiness"),
            note: "Configure web search backend and keys.",
        },
        Capability::McpConfig => Supported {
            proof: Proof::UiTest("SettingsMcpUITests.testImportInspectEditAndRemoveInTheSampleProfile"),
            note: "Import, add, edit, remove, test and OAuth sign-in for MCP servers.",
        },
        Capability::MemoryConfig => Supported {
            proof: Proof::UiTest("SettingsMemoryUITests.testHistoryShowsThePatchAndRevertRestoresTheFile"),
            note: "Edit memory files and profile settings, inspect patches and revert commits.",
        },
        Capability::PermissionsConfig => Supported {
            proof: Proof::UiTest(
                "SettingsPermissionsUITests.testTheOpenSessionsModeIsSetFromSettingsAndFromTheSlashCommand",
            ),
            note: "Configure defaults, rules, grants and current session permission mode.",
        },
        Capability::DependenciesAndAgentDefaults => Supported {
            proof: Proof::UiTest(
                "SettingsAgentUITests.testFindsAgentDefaultsAndEditsTheHostProfileWithoutAConversation",
            ),
            note: "Manage host dependencies and agent defaults (idle stop, approval timeout, compaction).",
        },
        Capability::DiagnosticsAndConfigView => Supported {
            proof: Proof::UiTest("SettingsDiagnosticsUITests.testDiagnosticsShowFindingsFixesAndGithub"),
            note: "Inspect host diagnostics, suggested fixes, GitHub reachability and redacted `config.toml`.",
        },
        Capability::AppearanceAndTextSize => Supported {
            proof: Proof::UiTest("SettingsDeviceUITests.testAppearanceChoicesAreAccessibleAndPersist"),
            note: "System/Light/Dark/Tokyo Night/Custom appearance and 3 text-size steps saved on device.",
        },
        Capability::HardwareShortcuts => Supported {
            proof: Proof::UiTest("SettingsDeviceUITests.testHardwareShortcutCanBeReassignedAndUsedAfterRelaunch"),
            note: "Hardware keyboard shortcuts with collision-checked rebinding and reset.",
        },
        Capability::ForegroundNotifications => Supported {
            proof: Proof::UiTest("SettingsDeviceUITests.testNotificationPreferencesPersistWithoutHidingDecisions"),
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

/// Executable bridge conformance tests invoked directly by `supported_capabilities_have_valid_proofs`.
fn prove_prompt_and_commands() {
    let all = crate::conversation::builtin_suggestions();
    for required in ["retry", "compact", "thinking", "model", "permissions", "rename", "fork", "rewind", "schedule"] {
        let item = all.iter().find(|s| s.name == required).unwrap_or_else(|| panic!("missing /{required}"));
        assert!(item.available, "/{required} should be available on mobile");
    }
}

fn prove_model_role_command() {
    let all = crate::conversation::builtin_suggestions();
    let model = all.iter().find(|s| s.name == "model").expect("missing /model");
    assert!(model.available, "/model must be available for @role switching");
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
        | Command::Mode { .. }
        | Command::ExitMode
        | Command::Resume(_)
        | Command::Fork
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
        | Command::Stop
        | Command::Bash { .. }
        | Command::From { .. } => "supported",
        Command::Review(_) => "adapted: Changes inspector + plan review",
        Command::KillJobs(Some(_)) => "supported",
        Command::KillJobs(None) => "deferred: KillAllJobs",
    }
}

fn ui_test_methods() -> BTreeSet<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../UITests");
    let mut methods = BTreeSet::new();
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
    methods
}

const PARITY_DOC_HEADER: &str = "\
# Desktop capabilities on iPhone and iPad

Compare the [desktop guide](../desktop-app.md). This document is generated from and verified against \
[`crates/mu-front/src/capability.rs`](../../crates/mu-front/src/capability.rs) and \
[`ios/rust/src/capability.rs`](../../ios/rust/src/capability.rs); any drift fails `cargo test --manifest-path ios/rust/Cargo.toml --lib`.

- **Supported**: capability works on mobile (verified by an executable Rust bridge test and/or an `ios/UITests` method).
- **Deferred**: genuine capability gap, ratcheted by `MAX_DEFERRED` so it cannot grow silently.
- **Platform-different**: intentional architectural difference rather than a missing capability.

For the low-level desktop action registry inventory, see [ios-actions.md](ios-actions.md).";

fn rendered_parity_doc() -> String {
    render_parity_doc(PARITY_DOC_HEADER, |cap| match mobile_status(cap) {
        MobileStatus::Supported { note, .. } => ("Supported", note),
        MobileStatus::Deferred { gap } => ("Deferred", gap),
        MobileStatus::PlatformDifferent { reason } => ("Platform-different", reason),
    })
}

fn validate_contract(
    status_fn: impl Fn(Capability) -> MobileStatus,
    ui_tests: &BTreeSet<String>,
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
                match proof {
                    Proof::UiTest(name) => {
                        if !ui_tests.contains(name) {
                            errors.push(format!("{}: missing UITest `{name}`", cap.id()));
                        }
                    }
                    Proof::Both { bridge, ui_test } => {
                        bridge();
                        if !ui_tests.contains(ui_test) {
                            errors.push(format!("{}: missing UITest `{ui_test}`", cap.id()));
                        }
                    }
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
    let ui_tests = ui_test_methods();
    if let Err(errors) = validate_contract(mobile_status, &ui_tests, MAX_DEFERRED) {
        panic!("Capability parity contract failed:\n{}", errors.join("\n"));
    }
}

#[test]
fn all_mu_front_builtin_commands_are_accounted_for() {
    let suggestions = crate::conversation::builtin_suggestions();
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
fn ratchet_and_missing_uitest_fail_closed() {
    let ui_tests = ui_test_methods();
    let err = validate_contract(mobile_status, &ui_tests, MAX_DEFERRED - 1).unwrap_err();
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
            other => mobile_status(other),
        },
        &ui_tests,
        MAX_DEFERRED,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|e| e.contains("missing UITest `NonExistentUITests.testFake`")),
        "expected missing UITest failure, got: {err:?}"
    );
}
