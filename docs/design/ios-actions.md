# Desktop actions on iPhone and iPad

See [mobile workflows](ios-parity.md). Each ID names one desktop action, command, pane, picker, view or transcript variant. The middle column names an iOS source file and symbol, a UI test, or an explicit exclusion. A source reference identifies the implementation, not a claim that the shortcut or layout is identical. Slash IDs refer to the literal command, even when a button does the same job.

| Desktop IDs | Mobile evidence | Behavior or exact difference |
| --- | --- | --- |
| chat.toggle_expanded depth.Compact depth.Outline depth.Expanded | ConversationFlowUITests.testNotesConversation | Cycle from collapsed work to open groups to open details and back. |
| row.Work row.Explore transcript.Group transcript.Entry | ConversationFlowUITests.testNotesConversation | Expand consecutive work or reads and searches without hiding messages. |
| transcript.Job | ConversationFlowUITests.testFourBackgroundJobsStayCompact | Open the background command group for single-line rows and each command for output. The transcript detail cycle applies to both folds. |
| transcript.Chips | ConversationFlowUITests.testLiveJobTail | The jobs button opens the live inspector independently of transcript disclosure. |
| transcript.Prose | ConversationFlowUITests.testNotesConversation | Read formatted assistant text and search it without markup. |
| row.Agent | ConversationFlowUITests.testNotesConversation | Group calls for one job. |
| chat.toggle_thinking transcript.Thinking transcript.Thoughts | ConversationFlowUITests.testNotesConversation | Show thinking separately or fold it into adjacent work. |
| row.Block reply.fold transcript.Tool | ConversationFlowUITests.testNotesConversation | Tap a row to disclose its details or fold it again. |
| composer.CommandsWanted | SessionViewController.loadSuggestions | Fetch slash suggestions when the composer needs them. |
| composer.ChipOpened | SessionViewController.chooseModel | Fetch models on every open rather than showing a cached list while refreshing. |
| session.DraftHostFallback | excluded | A draft cannot automatically switch back to a local host when its remote disappears. |
| composer.Submitted | SessionViewController.submit | Submit the draft to the current session. |
| composer.Key | SessionViewController.keyFocus | Route hardware shortcuts to the focused conversation. |
| composer.Error | excluded | No host path paste or unreadable host image path warning. |
| composer.Chose chip.Thinking | SessionViewController.setThinking | Choose a thinking level for this session. |
| composer.PrBadge | PullRequestsUITests.testTheChipOpensTheSessionsPullRequest | Tap the linked PR number beside the session status; touch and hold for other linked PRs. |
| composer.FocusConnection | excluded | Tab navigation from a draft to the reconnect buttons is desktop-only. |
| chat.abort composer.Abort | SessionViewController.interrupt | Interrupt the current turn. |
| chat.queue | ComposerDecisionsUITests.testQueueSteerAndMultilineEditor | Queue a follow-up during a turn. |
| chat.pop_queue composer.PopQueue | ComposerDecisionsUITests.testTakeBackNewestKeepsAnExistingDraft | Take back the newest queued message without overwriting the unsent draft. |
| chat.cycle_thinking composer.CycleThinking | SessionViewController.cycleThinking | Cycle the current reasoning level. |
| chat.model_picker composer.ChipWanted chip.Model | ComposerDecisionsUITests.testModelSheetSearchesTheWholeCatalogueAndSwitches | Search models and switch the session. |
| chat.mode_picker chip.Mode | SettingsPermissionsUITests.testTheOpenSessionsModeIsSetFromSettingsAndFromTheSlashCommand | Choose the running session's tool permissions under Settings or with `/permissions`; no composer mode chip. |
| chat.folder_picker | DraftAgentViewController.textChanged | Complete a remote working directory when starting an agent. |
| chat.host_picker | ConnectViewController.fill | Choose a saved SSH connection before starting a draft. |
| chat.toggle_todo | SessionViewController.showProgress | Open progress in a sheet rather than a tile overlay. |
| chat.preview_attachment composer.Preview | ComposerDecisionsUITests.testAttachmentPreviewZoomsAndRemoves | Open an attached image before sending. |
| chat.toggle_grow | SessionViewController.openEditor | Expand to the full-screen editor. |
| chat.edit_external | excluded | The mobile editor cannot launch a host terminal editor. |
| chat.reply chat.browse_transcript | TranscriptContentUITests.testSelectingAReplyInTheSheetQuotesItIntoTheDraft | Long-press an assistant reply and choose **Select Text…**. Use native selection handles across its blocks, or use **Select Messages** to mark whole rows across the transcript. |
| chat.jobs | Workspace.keyJobs | Open the session jobs inspector. |
| chat.job_cancel jobs.kill | SupervisionUITests.testProgressJobOutputAndStopOnAPhone | Stop one running job after confirmation. |
| chat.job_next chat.job_prev | excluded | The composer has no cursor cycling through jobs. |
| chat.job_mark_cancel chat.job_unmark | excluded | Jobs are stopped from details, not marked in the composer. |
| chat.history_prev chat.history_next | SessionViewController.browseHistory | Browse previous and next drafts. |
| chat.paste_image | ConversationViews.paste | Paste a picture into the composer. |
| chat.complete | SessionViewController.acceptSuggestion | Accept the selected slash completion. |
| chat.accept_ghost | excluded | No inline ghost text is offered in the composer. |
| chat.menu_prev chat.menu_next | SessionViewController.stepSuggestion | Navigate slash suggestions in either direction. |
| chat.menu_close | SessionViewController.keyInterrupt | Dismiss suggestions with Escape. |
| editor.submit | SessionViewController.submit | Send the current message. |
| editor.newline editor.backspace editor.delete | ConversationViews.ComposerTextView | Use standard multiline text input. |
| editor.down editor.up editor.left editor.right editor.home editor.end | ConversationViews.ComposerTextView | UIKit handles native text cursor movement. |
| editor.word_left editor.word_right editor.delete_word_back editor.delete_word_fwd | ConversationViews.ComposerTextView | Use platform word editing rather than configurable chords. |
| editor.kill_bol editor.kill_eol editor.yank | excluded | No desktop line-kill buffer or yank command. |
| text.Undo text.Redo | ConversationViews.ComposerTextView | The system text view manages undo history. |
| text.Cut text.Copy text.Paste text.SelectAll | ConversationViews.ComposerTextView | Native edit menu on the message field. |
| reply.cancel reply.close reply.clear | SessionViewController.endSelecting | Leaving selection clears the marked blocks. |
| reply.mark | ConversationFlowUITests.testNotesConversation | Select individual transcript rows. |
| reply.copy reply.quote | SelectText.SelectTextViewController | **Copy** puts the selected text on the pasteboard; **Quote** closes the sheet and appends it to the draft without sending. **Select Messages** also copies or quotes whole marked rows. |
| reply.copy_block | excluded | No separate shortcut to copy all descendants of a heading. |
| reply.top | SessionViewController.scrollTop | Jump to the oldest loaded row. |
| reply.bottom | SessionViewController.scrollBottom | Return to the latest message. |
| reply.up reply.down | excluded | Touch scrolling has no persistent keyboard row cursor. |
| reply.left reply.right | excluded | Tap a heading rather than moving a cursor between parent and child. |
| reply.extend_up reply.extend_down reply.extend_left reply.extend_right | SelectText.SelectTextViewController | Extend a continuous range within one reply with UIKit's native text selection, not a cursor across transcript rows. |
| reply.page_up reply.page_down reply.half_up reply.half_down | excluded | Native scrolling lacks fixed page and half-page steps. |
| reply.extend_page_up reply.extend_page_down | excluded | Selection cannot extend by a page. |
| reply.extend_top reply.extend_bottom | excluded | **Select All** covers one assistant reply, not the transcript from an anchor to either endpoint. |
| reply.goto_prefix | excluded | Top has a direct shortcut instead of a two-key prefix. |
| reply.unit_start reply.unit_end | excluded | No transcript cursor for within-unit boundary jumps. |
| reply.block_prev reply.block_next | excluded | Prompt navigation does not step through every block. |
| reply.prev_reply reply.next_reply | excluded | Jump targets are prompts, not assistant replies. |
| reply.open_in_tile view.ToolOutput | excluded | Details expand inline, not in an independent output tile. |
| reply.quick_look | TranscriptContentUITests.testQuickLookOpensFromAToolCard | Long-press a tool card for **Preview Output** or **Quick Look** on its host file. Tap a sent prompt image to zoom. |
| agents.Open tile.Agents palette.AttachAgent | AgentsViewController.open | Open a session from the agent list. |
| agents.OpenAs | Workspace.open | Replace the current agent or open beside it on iPad; no tabs. |
| agents.Close | excluded | The agent list is the workspace entry point, not a closable tile. |
| agents.Head | excluded | No interactive project headings or scope pills. |
| agents.CycleScope agents.CycleGroup | excluded | Cannot regroup agents or cycle list scope. |
| agents.Message | excluded | No direct message from a list row. |
| agents.Cancel agents.Terminate | SessionHistory.perform | Interrupt or stop an agent. |
| jobs.open job.Open | SupervisionUITests.testReadsChildTranscriptWithLiveModelChangeAndLongRetainedJobOutput | Open retained command output or a read-only child transcript from a listed job. |
| job.Close | Inspection.close | Dismiss the jobs inspection panel. |
| job.Kill | SupervisionUITests.testProgressJobOutputAndStopOnAPhone | Stop one running job after confirmation. |
| job.KillAll | excluded | No bulk job cancellation. |
| job.OpenPorts | excluded | No forwarding of job ports. |
| jobs.open_replace | Workspace.replace | Replace the focused session. |
| jobs.open_split window.split_right | Workspace.keyBeside | Open a second session beside the first on wide iPad. |
| jobs.open_tab | excluded | Sessions cannot open in a separate tab strip. |
| jobs.close | Inspection.close | Dismiss the jobs inspection panel. |
| jobs.up jobs.down jobs.page_up jobs.page_down | excluded | Jobs scroll by touch without a row or page keyboard cursor. |
| jobs.top jobs.bottom | excluded | Job list has no dedicated endpoint commands. |
| jobs.switch_tab | excluded | Agent list and jobs are separate screens, not adjacent tabs. |
| jobs.kill_all | excluded | Only single-job cancellation is offered. |
| jobs.message | AgentMessageUITests.testMessageAnotherAgentKeepsTheCurrentConversation | Pick another live agent on this host and send a message without leaving the conversation. |
| jobs.stop jobs.terminate window.stop_agent | SessionHistory.perform | Cancel the turn or stop the agent from its lifecycle actions. |
| jobs.take | excluded | Shared sessions have no forced takeover action. |
| jobs.find | AgentsViewController.updateSearchResults | Filter the agent list by search text. |
| jobs.cycle_scope window.cycle_agent_scope | excluded | The list does not cycle through tab, project and live scopes. |
| jobs.cycle_group window.cycle_agent_group | excluded | Status sections cannot switch to project or flat grouping. |
| jobs.fold | excluded | Agent-list status sections are fixed, not collapsible project sections. |
| jobs.open_port | excluded | The SSH client does not forward job ports to the browser. |
| jobs_input.cancel jobs_input.clear | excluded | There is no separate job-message prompt to clear or cancel. |
| jobs_input.backspace jobs_input.delete_word_back | excluded | No editable job notification field. |
| palette.run | Sheets.choose | Tap a search result to run it. |
| palette.cancel | Sheets.close | Dismiss the searchable picker. |
| palette.next palette.prev | excluded | Picker results have no keyboard highlight beyond slash suggestions. |
| select.choose select.toggle | ConversationViews.toggle | Select one option or toggle multiple answers. |
| select.note select.note_empty | ConversationViews.RequestDock | Enter a note in the question's text field. |
| select.context_up select.context_down | Sheets.QuestionSheetViewController | Scroll the expanded question by touch. |
| select.cancel | Sheets.closeKey | Close the expanded question without answering. |
| select.back select.back_empty | excluded | Questions are presented together, not as sequential picker steps. |
| select.move_up select.move_down | excluded | Numbered choices replace a movable option cursor. |
| review.confirm | ComposerDecisionsUITests.testPlanReviewOpensInFullAndApproves | Read the document and submit the selected action. |
| review.note | ConversationViews.choices | Include typed feedback in the selected answer. |
| review.cancel | Sheets.closeKey | Dismiss the expanded document without submitting. |
| review.feedback_back | excluded | Feedback is inline, with no separate editing mode to leave. |
| review.copy | excluded | No command copies the full review document. |
| review.edit | excluded | Cannot edit a review file through a host editor. |
| review.open_in_tile | excluded | The document opens in a sheet rather than an independent tile. |
| review.toggle_focus review.to_actions | excluded | The document and its actions have no two-pane keyboard focus loop. |
| review.scroll_up review.scroll_down | Sheets.QuestionSheetViewController | Scroll the full document by touch. |
| review.page_up review.page_down | excluded | Document scrolling has no fixed keyboard page step. |
| review.top review.bottom review.doc_top review.doc_bottom | excluded | No keyboard endpoint commands in the review sheet. |
| review.select_next review.select_prev | excluded | Tap review actions directly instead of cycling the selected action. |
| review.tier_next review.tier_prev | excluded | Review actions do not expose model tiers. |
| review.slider_next review.slider_prev | excluded | There is no review model slider. |
| tile.Close | Workspace.keyClosePane | Close the focused session pane. |
| tile.Beside | Workspace.keyBeside | Open a session alongside the first on wide iPad. |
| tile.Pr tile.PrReview tile.Pulls | PullRequests.makePullRequestsSettings | Browse, open and review pull requests from Settings > Pull Requests rather than a tile. |
| memory.Save | SettingsMemoryUITests.testMemoryFileAndProfileSettingsCanBeEditedWithoutAConversation | Edit and save the host memory file in the app. |
| memory.OpenExternal | excluded | Use the in-app editor instead of opening the file externally. |
| palette.Close palette.SendSlash palette.Picked | SessionViewController.chooseCommand | Select a slash command or dismiss the command sheet. |
| palette.RunAction | excluded | The command picker does not dispatch arbitrary application shortcuts. |
| palette.SwitchLayout palette.SaveLayout | excluded | No picker for loading or saving named layouts. |
| palette.SwitchProfile palette.OpenWindow | excluded | No profile switching or launching profile windows from the command sheet. |
| palette.OpenView palette.OpenReference | excluded | The command sheet cannot open tiles or GitHub references. |
| window.agent_palette | Workspace.switcher | Switch agents from the workspace. |
| window.full_palette | SessionViewController.chooseCommand | Search commands separately from agents and app actions. |
| window.next_request | Workspace.keyWaiting | Navigate to a waiting agent. |
| window.new_tab window.close_tab window.rename_tab | excluded | Workspaces lack independently named session tabs. |
| window.next_tab window.prev_tab | excluded | Agent cycling does not preserve a tab order. |
| window.tab_1 window.tab_2 window.tab_3 window.tab_4 window.tab_5 window.tab_6 window.tab_7 window.tab_8 window.tab_9 | excluded | Numeric tab selection requires the desktop tab strip. |
| window.agent_1 window.agent_2 window.agent_3 window.agent_4 window.agent_5 window.agent_6 window.agent_7 window.agent_8 window.agent_9 | excluded | Numeric shortcuts select answers rather than indexed agent rows. |
| window.new_window window.close_window window.next_window | excluded | One workspace scene rather than independent app windows. |
| window.new_window_profile picker.WindowProfile | excluded | Connections cannot launch a second profile window. |
| window.split | AgentsViewController.newAgent | Start a new agent from the list. |
| window.split_down | excluded | The iPad split is horizontal only. |
| window.close_tile | Workspace.keyClosePane | Close the current session pane. |
| window.focus_next window.focus_right | Workspace.keyNextPane | Move focus to the other visible session. |
| window.focus_prev window.focus_left | Workspace.keyPreviousPane | Move focus back across the split. |
| window.focus_down window.focus_up | excluded | A single horizontal split has no vertical neighbor. |
| window.swap_left window.swap_right window.swap_up window.swap_down | excluded | Pane positions cannot be swapped by direction. |
| window.taller window.shorter window.wider window.narrower | excluded | Automatic pane sizing does not offer incremental resizing. |
| window.zoom | excluded | A pane cannot temporarily fill the split workspace. |
| window.zoom_in window.zoom_out window.zoom_reset | excluded | Text size follows Dynamic Type, not app zoom. |
| window.zoom_window system.Zoom | excluded | The system controls the outer window frame. |
| window.toggle_left_bar | TabletWorkspace.toggleSidebar | Show or hide Agents on a wide iPad. |
| window.focus_left_bar | excluded | No keyboard command focuses the agent list. |
| window.toggle_right_bar window.focus_right_bar | excluded | The tablet inspector is not a focusable desktop right sidebar. |
| window.open_view picker.Views | Inspection.select | Switch among mobile inspector views. |
| window.pin_view | excluded | Inspectors cannot be pinned across session changes. |
| window.save_layout picker.SaveLayout | excluded | Fixed workspace geometry cannot be saved as a named layout. |
| window.switch_layout picker.SwitchLayout | excluded | No desktop layout file loader. |
| window.switch_profile picker.Profile | ConnectViewController.fill | Choose a saved SSH connection with its host profile. |
| window.settings | Settings.presentSettings | Open Settings from the agent list or a session for this device, the host's profile and the session; desktop panes arrive as separate rows. |
| window.quit | excluded | iOS manages app termination and backgrounding. |
| system.Hide system.HideOthers system.ShowAll | excluded | Cross-app visibility belongs to the system app switcher. |
| system.Minimize system.FullScreen | excluded | Window presentation is controlled by iPadOS or iOS. |
| system.Updates | AgentLifecycleUITests.testInstallHostUpdate | Software Update manages the SSH host, not the mobile app. |
| system.Usage view.Usage | Workspace.keyUsage | Open usage for the current host. |
| usage.Refresh | InspectionUsage.reload | Reload profile usage and live account limits. |
| usage.Tab usage.NextTab usage.PrevTab | InspectionUsage.selectTab | Switch between Limits, Cost and Tokens tabs via segmented control or keyboard. |
| usage.Range | InspectionUsage.selectRange | Switch between 24h, 7d, 30d and 90d rolling usage ranges. |
| view.Session | SessionViewController.apply | Follow the live session transcript. |
| session.StartAgent | DraftAgentViewController.start | Launch an agent in the selected directory. |
| session.CancelStart | excluded | The launch sheet cannot cancel an in-flight start. |
| session.PickedHost | ConnectViewController.fill | Select the host on the connection screen. |
| session.Picker | SessionViewController.chooseCommand | Search supported commands in a sheet; individual desktop pickers are listed separately. |
| session.Attach | SessionViewController.attach | Attach over the selected SSH connection. |
| session.Notify | Workspace.refreshBanner | Show foreground attention banners, without OS background notifications. |
| session.Setup session.SetupCommand | excluded | No host configuration flow for bare or argument-bearing setup commands. |
| session.WebSetup | excluded | An agent cannot launch a web backend picker on the device. |
| session.Pushed | excluded | No host sign-in flow to receive login links or completion. |
| session.Connected | excluded | Connecting does not trigger import or project trust offers. |
| session.CloseTile | Workspace.closePane | Close a single session pane. |
| session.Reattach | SessionViewController.attach | Reconnect to an existing agent. |
| session.RestartAgent session.StopAgent | SessionHistory.perform | Restart or stop through the agent list. |
| session.UpdateHost | excluded | No remote updater on a wire mismatch. |
| session.NewAgent | ComposerFlowUITests.testDraftLaunchStartsCleanlyWithoutRedundantControls | Start an agent in a chosen directory from the list or with `/new`; model, thinking and permissions are changed in the session. |
| session.OpenView | Inspection.showInspection | Open the inspector for the selected session. |
| session.TogglePr | SessionViewController.openPullRequest | Tap the session's linked PR number to open its detail sheet above the conversation. |
| session.OpenPrRef | excluded | The session's linked PR chip opens the sheet, not a PR reference in transcript text. |
| session.ReloadConfig | excluded | No command reloads desktop configuration on the device. |
| session.OpenBlock | excluded | A transcript block cannot occupy an independent pane. |
| session.QuickLook | TranscriptContentUITests.testQuickLookOpensFromAToolCard | Preview retained tool output as text or open an available host file from the tool card. Sent prompt images still open from the transcript. |
| session.QuickLookFile | FileDownloadUITests.testQuickLookOpensAndCloses | Preview a host file in Quick Look; presented images also open at full size with Share. |
| session.HostFileWritten | excluded | The file viewer is read-only and has no write-back event. |
| session.Remote | excluded | Connect directly instead of listing another host’s session sources. |
| session.Move | SessionMoveUITests.testMovesAnIdleSessionToAnotherHostAndOpensItThere | Move an idle session between two saved direct SSH connections through this device. |
| dock.Ask | ComposerDecisionsUITests.testSeveralQuestionsAreAnsweredInTheirOwnSheet | Answer multiple pending questions in one sheet. |
| dock.Approve | ComposerDecisionsUITests.testLongApprovalIsReadInFullAndAllowed | Review the full command and approve once. |
| dock.Review | ComposerDecisionsUITests.testPlanReviewOpensInFullAndApproves | Inspect the full plan before choosing an action. |
| dock.Secret | AgentsViewController.confirmUnlock | Unlock a locked agent from the list. |
| dock.CommandSecret | SessionViewController.answer | Submit a masked command secret once. |
| dock.Connection | SessionViewController.updateControls | Display attachment and reconnection state in the conversation. |
| approval.Width | excluded | One-time approvals do not offer broader command matches. |
| approval.Pattern | excluded | No custom permission pattern editor. |
| approval.Scope | excluded | Cannot persist a grant to a session or profile. |
| setup.Login setup.ChatGpt setup.Logout | SettingsAccountsUITests.testAccountsKeysEndpointsAndChatGPTOnTheSampleHost | Use host Settings to configure keys and sign in to or out of ChatGPT. |
| setup.Web settings.WebSearch | SettingsWebUITests.testFreeProviderNeedsApprovalAndOffClearsIt | Choose the profile's search provider, approve keyless endpoints, or use stored credentials. |
| setup.Memory settings.Memory | SettingsMemoryUITests.testHistoryShowsThePatchAndRevertRestoresTheFile | Inspect memory history and revert a change; configure background review and size limits. |
| setup.Models setup.ModelSets | SettingsModels.makeModelsSettings | Edit the active set's roles and failovers and manage model sets in host Settings. |
| setup.Theme | excluded | The device has no desktop theme preview. |
| setup.ImportOffer | SettingsModelsUITests.testImportShowsWhatItCopiesAndRefreshReportsBack | Preview and confirm host model imports from omp or pi. |
| setup.TrustOffer | excluded | Cannot approve project MCP trust on connection. |
| setup.Mcp setup.McpAdd setup.McpImport settings.Mcp | SettingsMcp.makeMcpSettings | List, add and import host MCP servers; edit timeout and server instructions. |
| mcp.Enable mcp.Disable | SettingsMcp.makeMcpSettings | Change server availability for the selected host configuration. |
| mcp.Reconnect mcp.Test mcp.Login | SettingsMcpUITests.testOAuthSignInRefreshesTheInspectedToolList | Reconnect or sign in with OAuth, then inspect the reported tools. |
| mcp.Remove | SettingsMcpUITests.testImportInspectEditAndRemoveInTheSampleProfile | Confirm removal of a server from the host configuration. |
| updates.Check updates.One | AgentLifecycleUITests.testInstallHostUpdate | Check and update mu on the connected host. |
| updates.All | excluded | Only one SSH connection is active at a time. |
| view.Agents | AgentsViewController.applyFilter | Browse live agents, recent sessions and the full session archive; `/agents` opens the list. |
| view.Jobs | SupervisionUITests.testJobsAndUsageAliasesOpenTheRequestedInspectorTab | Inspect the session's background jobs from `/jobs` or Changes. |
| view.Review | ReviewFeedbackUITests.testQuotingChangedLinesKeepsTheDraftAndSendsNothing | Open Changes to inspect the worktree and quote selected lines. |
| view.Files | InspectionFiles.InspectionFilesController | Browse and preview host files. |
| view.Plan picker.Plans | PlansUITests.testParkedPlanCanBeRefinedSavedReopenedAndApproved | Browse parked plans and read their full text before refining or approving. |
| view.SubagentTranscript | SupervisionUITests.testReadsChildTranscriptWithLiveModelChangeAndLongRetainedJobOutput | Open a bounded child transcript and follow the actual model reported by the host. |
| view.Memory | SettingsMemory.makeMemorySettings | Read and edit user and project memory and reference notes in host settings. |
| /model | SessionViewController.chooseModel | Choose a session model. |
| /retry | SessionViewController.retry | Resend an unanswered request. |
| /rename | SessionViewController.promptRename | Set a session title. |
| /login /logout | SettingsUITests.testLogoutAliasListsStoredKeysWithoutRemovingThem | Open native Accounts or the confirmation-first sign-out list. |
| settings.Accounts | SettingsAccounts.makeAccountsSettings | Manage provider and search keys, custom endpoints and ChatGPT sign-in on the SSH host. |
| /web /dependencies | SessionViewController.openAlias | Open Web Search or Dependencies directly in Settings. |
| setup.Dependencies | SettingsDependenciesUITests.testPlanConfirmActivateAndRemoveOnTheSampleHost | Check dependencies, review host plans and confirm installs, activation or removal. |
| /mcp | SessionViewController.openAlias | Open MCP Servers directly in Settings. |
| /context | ContextInspectionUITests.testContextTrustRequiresConfirmationAndRefreshesBothLists | Inspect blocked imports and trusted directories; confirm grants and revocations. |
| /roles /modelset | SettingsUITests.testSettingsAliasesOpenTheirOwnScreens | Open separate model roles and model sets pages directly. |
| settings.Models | SettingsModels.makeModelsSettings | Manage the profile's roles, fallbacks and model sets without opening a session. |
| /theme | excluded | Open Appearance from Settings rather than invoking a slash command. |
| settings.Appearance | SettingsDeviceUITests.testAppearanceChoicesAreAccessibleAndPersist | Choose system, light, dark, Tokyo Night or a custom transcript palette, and a text size that follows Dynamic Type. |
| /memory | SessionViewController.openAlias | Open Memory directly in host Settings. |
| settings.Transcript | SettingsDeviceUITests.testTranscriptDefaultsUpdateAnOpenConversationAndSurviveRelaunch | Save work detail and thinking defaults on the device. |
| settings.Notifications | SettingsDeviceUITests.testNotificationPreferencesPersistWithoutHidingDecisions | Configure foreground banners and haptics for waiting and finished turns. No background delivery. |
| settings.Keys | SettingsDeviceUITests.testHardwareShortcutCanBeReassignedAndUsedAfterRelaunch | Rebind hardware shortcuts without changing native text editing. |
| settings.Status | SettingsDeviceUITests.testStatusPreferencesUpdateAnOpenConversation | Choose which status fields to display without hiding conversation controls. |
| /resume picker.Resume | AgentLifecycleUITests.testFindsAndResumesASessionBeyondRecentHistory | Search the profile-wide archive and resume a session outside the recent list. |
| /plans | PlansUITests.testParkedPlanCanBeRefinedSavedReopenedAndApproved | Read a parked plan, send feedback to refine it, save the revision, or approve it. |
| /deliver picker.Deliver | PlansUITests.testDeliverConfirmsThenReportsTheSampleWorktreeOutcome | Select and read a parked plan, confirm worktree delivery, and see the outcome in the conversation. |
| /rewind picker.Rewind | BranchUITests.testRewindRequiresConfirmationAndReturnsThePromptToTheComposer | Choose a host-provided prompt or reply, confirm, then continue from that point. |
| /review | excluded | The Changes inspector shows the worktree; plan review is still answered in the conversation. |
| /cd /refresh /reload | ComposerDecisionsUITests.testSessionDetailsAndTypedSessionActions | Change the live working directory, refresh Git and quota status, or reload host config and models. |
| /session | SessionViewController.showSessionDetails | See the title, directory, file, model, permissions and estimated context usage. |
| /skills /plugins | ContextInspectionUITests.testSkillsAndPluginsShowHostReportsWithoutRunningThem | Inspect skill descriptions and plugin status without invoking them. |
| /copy picker.Copy | SessionViewController.beginSelecting | Enter **Select Messages**, then copy whole marked blocks. For part of one assistant reply, use **Select Text…** in its menu instead. |
| /fork | SessionViewController.runSlash | Continue in a host-side copy while leaving the original session available. |
| /compact | ComposerDecisionsUITests.testSessionDetailsAndTypedSessionActions | Ask the agent to compact context with an optional focus. |
| /image | SessionViewController.openPhotos | Open the native photo picker without passing a host path. |
| /upload | FileUploadUITests.testUploadedFileListsReadsBackAndDuplicateKeepsBoth | Upload a Photos or Files item into the browsed host folder after confirming; a taken name can keep both. |
| /open picker.Open | FileDownloadUITests.testShareOpensTheSystemShareSheet | Open the Files inspector; a file's toolbar shares it, opens it in Quick Look or saves it to Files. `/open PATH` is not offered. |
| /remote | excluded | Listing and starting agents on other hosts stays out: the app connects directly via SSH. Settings > Remotes (`SettingsRemotes.makeRemotesSettings`) edits the host's `[remote.NAME]` entries only. |
| /move | SessionMoveUITests.testAFailedMoveSaysTheSessionIsRunningAgainAtTheSource | Choose a saved connection and confirm. If installation is refused, the app tries to restart the source. |
| /schedule | ScheduleUITests.testScheduleCreatesEditsPausesResumesAndRemovesASamplePrompt | Create, edit, pause, resume or remove a prompt scheduled on the attached agent. |
| /usage | SupervisionUITests.testJobsAndUsageAliasesOpenTheRequestedInspectorTab | Open profile costs and limits directly in the Usage inspector. |
| window.show_pull_requests view.PullRequests | PullRequests.makePullRequestsSettings | Open the pull request list from Settings, Pull Requests, on the SSH host's GitHub access. |
| pull_requests.my_prs pull_requests.review_requested | PullRequestsUITests.testListsReviewRequestedAndOwnPullRequests | Switch between the host user's own open pull requests and those waiting for their review. |
| pull_requests.down pull_requests.up pull_requests.next | excluded | There is no keyboard row cursor or feed cycling. On wire 49 or later, scrolling to the end loads more results when available. |
| pull_requests.open | PullRequestsUITests.testDetailShowsTheFailingCheckAndTheThread | Tap a pull request to read its checks, reviews, threads and commits. |
| pull_requests.browser | excluded | The pull request list opens details in-app, not in a browser. |
| pull_requests.refresh | PullRequests.makePullRequestsSettings | Pull to refresh the list; a detail reloads whenever it reappears. |
| pull_requests.search | PullRequests.makePullRequestsSettings | Search GitHub pull requests from the host with GitHub's own query syntax. |
| pull_requests.filter | excluded | The list has no agent-style text filter; use the search. |
| pull_requests.files | PullRequestDiffUITests.testTheDiffShowsAnAddedLineAndItsThreadAndAPendingCommentAfterConfirming | Open Files changed from a pull request's detail. |
| panel.CheckLog pr.check_log | PullRequestsUITests.testReadingACheckLogAndRerunning | Tap a failed or cancelled GitHub Actions job to read, search or copy its log tail (up to 200 lines and 64 KiB). Requires wire 49 or later. |
| panel.EditComment panel.DeleteComment pr.edit_comment pr.delete_comment | PullRequestsUITests.testEditingAndDeletingAComment | Tap an eligible conversation comment for **Edit** or **Delete** and confirm the host's preview. Requires wire 49 or later. |
| pr_diff.edit_comment | PullRequestManage.pendingActions | Edit a line comment from **Your pending comments** on PR detail, not in the file diff. Requires wire 49 or later. |
| pr_diff.file_comment | excluded | Comments target the conversation or lines, not an entire file. |
| pr_diff.filter | PullRequestDiffUITests.testTheFilterNarrowsTheFileList | Narrow the changed files by name. |
| pr_diff.find | PullRequestDiffUITests.testFindCountsAndStepsThroughMatchesAcrossFiles | **Find in diff** counts matches and steps between them across files in the loaded scope. |
| pr_diff.prev_file pr_diff.next_file | PullRequestDiffUITests.testPreviousAndNextMoveBetweenFiles | Step between changed files with **Previous file** and **Next file**, or `⌘[` and `⌘]`. |
| pr_diff.split | PullRequestDiffUITests.testSideBySideOnAWideScreen | Choose **Side by side** in **Diff options** at regular width (at least 700 pt); otherwise the diff uses one column. |
| pr_diff.whitespace | PullRequestDiffUITests.testHidingWhitespaceLeavesAnUnchangedLineThatIsStillCommentedOnTheNewSide | Choose **Hide whitespace** in **Diff options**; whitespace-only edits become context, preserving line numbers for comments. |
| pr_diff.copy | PullRequestFileDiff.tableView | Long-press a line for **Copy line**; there is no multi-line text selection in the diff. |
| window.show_pr view.Pr | PullRequestsUITests.testTheChipOpensTheSessionsPullRequest | Open the linked PR from its session chip as a sheet, not an inspector tile or separate shortcut. |
| pr.activate pr.back pr.toggle_passing panel.Activate panel.Back panel.TogglePassing | excluded | Tap rows and use Back to navigate; there is no desktop-style inspector cursor or toggle for passing checks. |
| pr.open pr.copy_url panel.Open panel.CopyUrl github.PinChanged | excluded | The linked PR opens in-app; there is no PR browser, copy-PR-URL or pin action. |
| pr.refresh panel.Refresh | PullRequestDetail.PullRequestDetailController | Reload the pull request whenever its screen appears or after a confirmed write. |
| pr.rerun panel.Rerun | PullRequestsUITests.testReadingACheckLogAndRerunning | **Re-run failed checks** appears for failed or cancelled Actions jobs when the viewer has write access. Requires wire 49 or later. |
| pr.send pr.send_review panel.Send panel.SendReview github.Send | excluded | Cannot send annotations or unresolved threads to an agent; **Send to Agent** in the rebase prompt only sends the stack rebase request. |
| pr.merge pr.merge_options panel.Merge panel.MergeOptions github.MergeOptionsChanged | PullRequestForms.PullRequestMergeForm | **Merge…** shows merge options and any reason merging is blocked, or offers **Add to merge queue** if required. Requires wire 49 or later. |
| pr.method_merge pr.method_rebase pr.method_squash panel.Method | PullRequestForms.prMethodName | Choose **Merge commit**, **Rebase and merge** or **Squash and merge** when the repository allows that method. |
| pr.commit_title pr.commit_message panel.CommitTitle panel.CommitMessage | PullRequestForms.PullRequestMergeForm | Edit **Commit title** and **Commit message** for merge or squash, not rebase. |
| pr.auto_merge panel.AutoMerge | PullRequestForms.PullRequestMergeForm | **Enable auto-merge** or **Turn off auto-merge** when offered. |
| pr.delete_after panel.DeleteAfter | PullRequestForms.PullRequestMergeForm | Turn on **Delete branch after merging** in the merge form when offered. |
| pr.delete_branch panel.DeleteBranch | PullRequestManage.updateMenu | Choose **Delete branch** in **More actions** when offered. |
| pr.update_branch panel.UpdateBranch | PullRequestManage.updateMenu | Choose **Update branch** from **More actions** when offered, then confirm. |
| pr.merge_stack pr.rebase_stack panel.MergeStack panel.RebaseStack github.Rebase | PullRequestsUITests.testAStackRebaseIsSentToTheAgent | **Merge stack…** shows the stack in bottom-first order; **Rebase stack…** asks before sending the request to the session's agent. Requires wire 49 or later. |
| pr.close pr.reopen panel.Close panel.Reopen | PullRequestsUITests.testClosingAndReopening | Choose **Close pull request** or **Reopen pull request** in **More actions** and confirm. Requires wire 49 or later. |
| pr.draft pr.ready panel.Draft panel.Ready | PullRequestManage.manageRows | **Convert to draft** is in **More actions**; **Mark ready for review** is on the detail page. |
| pr.edit panel.Edit prEdit.Save prEdit.Dismiss | PullRequestsUITests.testEditingTheTitle | Choose **Edit title and description** in **More actions**, then **Save** and confirm, or go back without saving. |
| prEdit.Step prEdit.Select prEdit.Move prEdit.Button | excluded | The metadata form uses native text fields and buttons, not desktop form navigation commands. |
| prForm.Step prForm.Activate | excluded | Focus or tap native review-form controls instead of stepping a desktop form cursor. |
| pr.conversation pr.reply pr_write.post pr_write.cancel panel.Conversation panel.Reply panel.WriteReviewText panel.CancelReviewText | PullRequestsUITests.testAddingACommentAsksFirstAndCancelChangesNothing | Comment on the conversation or reply to a thread; the host describes the write, and nothing is sent unless it is confirmed. |
| pr.resolve panel.Resolve | PullRequestsUITests.testReplyToAndResolveAThread | Resolve or reopen a review thread after confirming. |
| pr.dismiss_review panel.DismissReview | PullRequestsUITests.testDismissingAReview | Tap a dismissible review, give a reason and confirm **Dismiss review**. Requires wire 49 or later. |
| pr.files view.PrDiff panel.Files github.Files | PullRequestDiff.PullRequestDiffViewController | Open the changed files of a pull request, with a split list and diff on a wide iPad. |
| pr_diff.select pr_diff.focus pr_diff.close | PullRequestDiffUITests.testPreviousAndNextMoveBetweenFiles | Open a file from the list; Back closes it. |
| pr_diff.up pr_diff.down | excluded | Scroll with touch instead of moving a diff row cursor. |
| pr_diff.fold | excluded | Inline threads are not individually foldable; viewed marks collapse whole files. |
| pr_diff.viewed | PullRequestDiffUITests.testMarkingAFileViewedCollapsesItAndMovesTheProgress | **Mark viewed** collapses a file in **Whole PR**. Tap **Viewed. Show the diff** to reopen it, or tap the **Viewed** button to clear its GitHub mark. Requires wire 49 or later. |
| pr_diff.scope pr_diff.prev_commit pr_diff.next_commit | PullRequestDiffUITests.testOneCommitAtATimeWithoutCommenting | **Scope** offers **Whole PR**, **Since my last review** when available, or one commit at a time with previous and next commit buttons. Line comments need **Whole PR**. Scoped diffs require wire 49 or later. |
| pr_diff.next_thread pr_diff.prev_thread | PullRequestDiffUITests.testThreadJumpsCrossFilesAndOpenAViewedOne | Jump between review threads across the loaded files, opening a viewed file if needed. |
| pr_diff.open | excluded | No browser link for a PR file. |
| pr_diff.range | PullRequestDiffComposer.PullRequestLineCommentController | Use **Start the comment at** to extend a line comment backwards, with up to 30 earlier candidates on the same side of the same hunk. |
| pr_diff.range_up pr_diff.range_down | excluded | The range is chosen from a menu, not stepped by keyboard. |
| pr_diff.comment | PullRequestDiffUITests.testTheDiffShowsAnAddedLineAndItsThreadAndAPendingCommentAfterConfirming | Add a line comment to the pending review after confirming; the left side takes removed lines. |
| pr_diff.reply pr_diff.resolve | PullRequestsUITests.testReplyToAndResolveAThread | Reply to or resolve an inline thread from the pull request's thread list. |
| pr_diff.review pr_diff_write.approve pr_diff_write.request_changes pr_diff_write.review_comment | PullRequestsUITests.testRequestingChangesNeedsANote | Submit the pending review as **Approve**, **Request changes** (with a note) or **Comment**. On your own PR only **Comment** is available. |
| pr_diff_write.post pr_diff_write.cancel | PullRequestsUITests.testRequestingChangesNeedsANote | Confirm the host's description of the review or cancel it with nothing sent. |
| pr_diff.delete_comment | PullRequestManage.pendingActions | Delete one line comment from **Your pending comments** on PR detail and confirm. Requires wire 49 or later. |
| pr_diff.discard | PullRequestDetail.PullRequestDetailController | Discard your pending review and its unsent comments after confirming. |
