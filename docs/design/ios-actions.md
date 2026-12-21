# Desktop actions on iPhone and iPad

See [mobile workflows](ios-parity.md). Each ID names one desktop action, command, pane, picker, view or transcript variant. The middle column names an iOS source file and symbol, a UI test, or an explicit exclusion. A source reference identifies the implementation, not a claim that the shortcut or layout is identical. Slash IDs refer to the literal command, even when a button does the same job.

| Desktop IDs | Mobile evidence | Behavior or exact difference |
| --- | --- | --- |
| chat.toggle_expanded depth.Compact depth.Outline depth.Expanded | ConversationFlowUITests.testNotesConversation | Cycle from collapsed work to open groups to open details and back. |
| row.Work row.Explore transcript.Group transcript.Entry | ConversationFlowUITests.testNotesConversation | Expand consecutive work or reads and searches without hiding messages. |
| transcript.Job transcript.Chips | ConversationFlowUITests.testLiveJobTail | Expand recent job output independently or with transcript detail. The jobs button provides the compact count and opens the list. |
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
| composer.PrBadge | excluded | No linked pull request badge in the session bar. |
| composer.FocusConnection | excluded | Tab navigation from a draft to the reconnect buttons is desktop-only. |
| chat.abort composer.Abort | SessionViewController.interrupt | Interrupt the current turn. |
| chat.queue | ComposerDecisionsUITests.testQueueSteerAndMultilineEditor | Queue a follow-up during a turn. |
| chat.pop_queue composer.PopQueue | excluded | The queue can be cleared but its last item cannot be restored for editing. |
| chat.cycle_thinking composer.CycleThinking | SessionViewController.cycleThinking | Cycle the current reasoning level. |
| chat.model_picker composer.ChipWanted chip.Model | ComposerDecisionsUITests.testModelSheetSearchesTheWholeCatalogueAndSwitches | Search models and switch the session. |
| chat.mode_picker chip.Mode | excluded | Slash modes do not replace the desktop permission-mode picker. |
| chat.folder_picker | DraftAgentViewController.textChanged | Complete a remote working directory when starting an agent. |
| chat.host_picker | AgentsViewController.updateDestinationMenu | Choose the destination before starting a draft. |
| chat.toggle_todo | SessionViewController.showProgress | Open progress in a sheet rather than a tile overlay. |
| chat.preview_attachment composer.Preview | ComposerDecisionsUITests.testAttachmentPreviewZoomsAndRemoves | Open an attached image before sending. |
| chat.toggle_grow | SessionViewController.openEditor | Expand to the full-screen editor. |
| chat.edit_external | excluded | The mobile editor cannot launch a host terminal editor. |
| chat.reply chat.browse_transcript | SessionViewController.beginSelecting | Use block selection in the transcript instead of a separate picker. |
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
| reply.copy reply.quote | ConversationFlowUITests.testNotesConversation | Copy or quote selected messages. |
| reply.copy_block | excluded | No separate shortcut to copy all descendants of a heading. |
| reply.top | SessionViewController.scrollTop | Jump to the oldest loaded row. |
| reply.bottom | SessionViewController.scrollBottom | Return to the latest message. |
| reply.up reply.down | excluded | Touch scrolling has no persistent keyboard row cursor. |
| reply.left reply.right | excluded | Tap a heading rather than moving a cursor between parent and child. |
| reply.extend_up reply.extend_down reply.extend_left reply.extend_right | excluded | Multi-selection marks individual blocks, not keyboard-extended ranges. |
| reply.page_up reply.page_down reply.half_up reply.half_down | excluded | Native scrolling lacks fixed page and half-page steps. |
| reply.extend_page_up reply.extend_page_down | excluded | Selection cannot extend by a page. |
| reply.extend_top reply.extend_bottom | excluded | No range anchor for selecting through either transcript endpoint. |
| reply.goto_prefix | excluded | Top has a direct shortcut instead of a two-key prefix. |
| reply.unit_start reply.unit_end | excluded | No transcript cursor for within-unit boundary jumps. |
| reply.block_prev reply.block_next | excluded | Prompt navigation does not step through every block. |
| reply.prev_reply reply.next_reply | excluded | Jump targets are prompts, not assistant replies. |
| reply.open_in_tile view.ToolOutput | excluded | Details expand inline, not in an independent output tile. |
| reply.quick_look | ConversationFlowUITests.testPromptImageOpensFromTranscript | Tap a sent prompt image to open the zoom viewer. |
| agents.Open tile.Agents palette.AttachAgent | AgentsViewController.open | Open a session from the agent list. |
| agents.OpenAs | Workspace.open | Replace the current agent or open beside it on iPad; no tabs. |
| agents.Close | excluded | The agent list is the workspace entry point, not a closable tile. |
| agents.Head | excluded | No interactive project headings or scope pills. |
| agents.CycleScope agents.CycleGroup | excluded | Cannot regroup agents or cycle list scope. |
| agents.Message | excluded | No direct message from a list row. |
| agents.Cancel agents.Terminate | SessionHistory.perform | Interrupt or stop an agent. |
| jobs.open job.Open | excluded | Job details show recent output, not a separate transcript or full output tile. |
| job.Close | Inspection.close | Dismiss the jobs inspection panel. |
| job.Kill | SupervisionUITests.testProgressJobOutputAndStopOnAPhone | Stop one running job after confirmation. |
| job.KillAll | excluded | No bulk job cancellation. |
| job.Diff job.Apply | excluded | No child worktree diff or merge. |
| job.OpenPorts | excluded | No forwarding of job ports. |
| jobs.open_replace | Workspace.replace | Replace the focused session. |
| jobs.open_split window.split_right | Workspace.keyBeside | Open a second session beside the first on wide iPad. |
| jobs.open_tab | excluded | Sessions cannot open in a separate tab strip. |
| jobs.close | Inspection.close | Dismiss the jobs inspection panel. |
| jobs.up jobs.down jobs.page_up jobs.page_down | excluded | Jobs scroll by touch without a row or page keyboard cursor. |
| jobs.top jobs.bottom | excluded | Job list has no dedicated endpoint commands. |
| jobs.switch_tab | excluded | Agent list and jobs are separate screens, not adjacent tabs. |
| jobs.kill_all | excluded | Only single-job cancellation is offered. |
| jobs.diff | excluded | Review covers the session rather than a child worktree. |
| jobs.apply | excluded | The jobs inspector cannot apply child worktree changes. |
| jobs.message | excluded | No agent-list notification composer. |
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
| tile.Pr tile.PrReview tile.Pulls | excluded | Cannot open GitHub pull request lists, details or reviews. |
| memory.Save memory.OpenExternal | excluded | Cannot save memory files or edit them externally. |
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
| window.settings | excluded | Connection configuration does not expose the desktop settings window. |
| window.quit | excluded | iOS manages app termination and backgrounding. |
| system.Hide system.HideOthers system.ShowAll | excluded | Cross-app visibility belongs to the system app switcher. |
| system.Minimize system.FullScreen | excluded | Window presentation is controlled by iPadOS or iOS. |
| system.Updates | excluded | Xcode-installed builds do not run the desktop updater. |
| system.Usage view.Usage | Workspace.keyUsage | Open usage for the current host. |
| usage.Refresh | InspectionUsage.reload | Reload the usage summary. |
| usage.Tab usage.NextTab usage.PrevTab | excluded | Usage shows combined sections instead of limits, costs and tokens tabs. |
| usage.Range | excluded | Usage does not offer selectable date ranges. |
| view.Session | SessionViewController.apply | Follow the live session transcript. |
| session.StartAgent | DraftAgentViewController.start | Launch an agent in the selected directory. |
| session.CancelStart | excluded | The launch sheet cannot cancel an in-flight start. |
| session.PickedHost | AgentsViewController.choose | Select a destination before creating the agent. |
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
| session.NewAgent | AgentsViewController.newAgent | Start another agent from the list. |
| session.OpenView | Inspection.showInspection | Open the inspector for the selected session. |
| session.TogglePr session.OpenPrRef | excluded | Neither a PR badge nor a linked reference opens a GitHub panel. |
| session.ReloadConfig | excluded | No command reloads desktop configuration on the device. |
| session.OpenBlock | excluded | A transcript block cannot occupy an independent pane. |
| session.QuickLook | ConversationFlowUITests.testPromptImageOpensFromTranscript | Preview images attached to prompts, not tool output. |
| session.HostFileWritten | excluded | The file viewer is read-only and has no write-back event. |
| session.Remote | AgentsViewController.updateDestinationMenu | List host destinations when the menu opens, separately from the desktop remote command. |
| session.Move | excluded | The workspace cannot transfer sessions between hosts. |
| dock.Ask | ComposerDecisionsUITests.testSeveralQuestionsAreAnsweredInTheirOwnSheet | Answer multiple pending questions in one sheet. |
| dock.Approve | ComposerDecisionsUITests.testLongApprovalIsReadInFullAndAllowed | Review the full command and approve once. |
| dock.Review | ComposerDecisionsUITests.testPlanReviewOpensInFullAndApproves | Inspect the full plan before choosing an action. |
| dock.Secret | AgentsViewController.confirmUnlock | Unlock a locked agent from the list. |
| dock.CommandSecret | SessionViewController.answer | Submit a masked command secret once. |
| dock.Connection | SessionViewController.updateControls | Display attachment and reconnection state in the conversation. |
| approval.Width | excluded | One-time approvals do not offer broader command matches. |
| approval.Pattern | excluded | No custom permission pattern editor. |
| approval.Scope | excluded | Cannot persist a grant to a session or profile. |
| setup.Login setup.ChatGpt setup.Logout | excluded | SSH credentials do not configure provider or ChatGPT sign-ins. |
| setup.Web | excluded | No search backend credential flow. |
| setup.Memory | excluded | No host memory history browser. |
| setup.Models setup.ModelSets | excluded | Cannot edit host role fallbacks or model sets. |
| setup.Theme | excluded | The device has no desktop theme preview. |
| setup.ImportOffer | excluded | Cannot import settings from omp or pi. |
| setup.TrustOffer | excluded | Cannot approve project MCP trust on connection. |
| setup.Mcp setup.McpAdd setup.McpImport | excluded | Cannot list, register or import MCP servers. |
| mcp.Enable mcp.Disable | excluded | No switches for MCP server availability. |
| mcp.Reconnect mcp.Test | excluded | No connection or diagnostic actions for MCP servers. |
| mcp.Login | excluded | No OAuth flow for MCP servers. |
| mcp.Remove | excluded | No host server removal action. |
| updates.Check | excluded | No installed desktop version checks on the phone. |
| updates.All updates.One | excluded | Cannot upgrade one or all installations from the device. |
| view.Agents | AgentsViewController.applyFilter | Browse live agents and recent sessions. |
| view.Jobs | InspectionJobs.InspectionJobsController | Inspect the session's background jobs. |
| view.Review | ReviewFeedbackUITests.testQuotingReviewLinesKeepsTheDraftAndSendsNothing | Inspect changes and quote selected lines. |
| view.Files | InspectionFiles.InspectionFilesController | Browse and preview host files. |
| view.Plan picker.Plans | excluded | Active plan approval does not provide a parked-plan browser. |
| view.SubagentTranscript | excluded | The job inspector has recent output but no child transcript. |
| view.Memory | excluded | No host memory file editor. |
| /model | SessionViewController.chooseModel | Choose a session model. |
| /retry | SessionViewController.retry | Resend an unanswered request. |
| /rename | SessionViewController.promptRename | Set a session title. |
| /login /logout settings.Accounts | excluded | Device SSH identity cannot manage provider OAuth or API keys. |
| /web settings.WebSearch | excluded | Host search provider configuration is not exposed. |
| /dependencies setup.Dependencies | excluded | The mobile client cannot install, activate or remove tools on the host. |
| /mcp settings.Mcp | excluded | No host MCP server configuration or reconnect panel. |
| /context | excluded | No slash command for inspecting context usage. |
| /roles /modelset settings.Models | excluded | Picking a model cannot edit host roles or model sets. |
| /theme settings.Appearance | excluded | System appearance replaces the desktop theme picker. |
| /memory settings.Memory | excluded | Memory configuration and history are host-only. |
| settings.Transcript | excluded | Session disclosure controls do not persist desktop transcript defaults. |
| settings.Notifications | excluded | No configurable desktop notification rules or background delivery. |
| settings.Keys | excluded | Hardware shortcuts cannot be rebound in the app. |
| settings.Status | excluded | Desktop status bar configuration has no mobile editor. |
| /resume | excluded | Resume is an agent-list action, not a slash command. |
| picker.Resume | AgentsViewController.resume | Resume from recent directory history rather than the global archive. |
| /plans | excluded | No command opens parked plans. |
| /deliver picker.Deliver | excluded | No picker for running parked plans. |
| /rewind picker.Rewind | excluded | Cannot rewind the session to a previous turn. |
| /review | excluded | Use the Review button instead of a slash command. |
| /cd | excluded | Directory selection is available before launch only. |
| /refresh /reload | excluded | No command refreshes host instructions or reloads host extensions. |
| /session | excluded | No command opens the session information report. |
| /skills /plugins | excluded | Completion does not provide skill and plugin inspection reports. |
| /copy picker.Copy | excluded | Copy selected blocks directly rather than choosing from a reply and code picker. |
| /fork | excluded | No command creates a session branch. |
| /compact | excluded | No command requests manual context compaction. |
| /image /upload | excluded | Choose attachments through native pickers, not host path commands. |
| /open picker.Open | excluded | Files inspector cannot launch paths in an external host app. |
| /remote | excluded | Connect directly via SSH rather than managing host session sources. |
| /move | excluded | A session cannot be relocated to another destination. |
| /schedule | excluded | No command creates scheduled prompts. |
| /usage | excluded | Usage is opened from the inspector, not a slash command. |
| window.show_pull_requests view.PullRequests | excluded | No GitHub pull request list on the SSH client. |
| pull_requests.my_prs pull_requests.review_requested | excluded | No author or review-requested GitHub feeds. |
| pull_requests.down pull_requests.up pull_requests.next | excluded | No cursor or pagination for GitHub feed results. |
| pull_requests.browser pull_requests.open | excluded | No selected GitHub feed item to open externally or in a panel. |
| pull_requests.refresh | excluded | Agent refresh does not fetch GitHub feeds. |
| pull_requests.search pull_requests.filter | excluded | Agent search cannot search or filter GitHub pull requests. |
| pull_requests.files | excluded | No Files Changed view from a pull request list. |
| panel.CheckLog pr.check_log | excluded | Cannot open a GitHub check log. |
| panel.EditComment panel.DeleteComment pr.edit_comment pr.delete_comment | excluded | Cannot edit or delete posted GitHub comments. |
| pr_diff.edit_comment pr_diff.file_comment | excluded | Cannot edit a pending review comment or comment on an entire file. |
| pr_diff.filter pr_diff.find | excluded | No GitHub diff file filter or text search. |
| pr_diff.prev_file pr_diff.next_file | excluded | No stepping between files of a GitHub review. |
| pr_diff.split pr_diff.whitespace | excluded | No split GitHub comparison or whitespace toggle. |
| pr_diff.copy | excluded | Local review excerpts cannot copy a selection from a GitHub diff. |
| window.show_pr view.Pr | excluded | No linked pull request inspector for sessions. |
| pr.activate pr.back pr.toggle_passing panel.Activate panel.Back panel.TogglePassing | excluded | No PR inspector cursor, history or check folds. |
| pr.open pr.copy_url panel.Open panel.CopyUrl github.PinChanged | excluded | No opening, copying or pinning linked GitHub PRs. |
| pr.refresh pr.rerun panel.Refresh panel.Rerun | excluded | Cannot fetch PR state or rerun GitHub checks. |
| pr.send pr.send_review panel.Send panel.SendReview github.Send | excluded | Cannot send GitHub annotations or unresolved threads to an agent. |
| pr.merge pr.merge_options panel.Merge panel.MergeOptions github.MergeOptionsChanged | excluded | Cannot configure or execute a GitHub merge. |
| pr.method_merge pr.method_rebase pr.method_squash panel.Method | excluded | No GitHub merge strategy selector. |
| pr.commit_title pr.commit_message panel.CommitTitle panel.CommitMessage | excluded | No merge commit text editor. |
| pr.auto_merge panel.AutoMerge | excluded | Cannot change GitHub auto-merge state. |
| pr.delete_after pr.delete_branch panel.DeleteAfter panel.DeleteBranch | excluded | No immediate or post-merge branch deletion controls. |
| pr.update_branch panel.UpdateBranch | excluded | No GitHub branch update action. |
| pr.merge_stack pr.rebase_stack panel.MergeStack panel.RebaseStack github.Rebase | excluded | No stack merge or rebase operations. |
| pr.close pr.reopen panel.Close panel.Reopen | excluded | Cannot change GitHub PR open state. |
| pr.draft pr.ready panel.Draft panel.Ready | excluded | Cannot change GitHub review readiness. |
| pr.edit panel.Edit prEdit.Save prEdit.Dismiss | excluded | Cannot edit a PR title or description. |
| prEdit.Step prEdit.Select prEdit.Move prEdit.Button | excluded | No PR metadata form navigation or selection. |
| prForm.Step prForm.Activate | excluded | No GitHub review form control navigation or activation. |
| pr.conversation pr.reply pr_write.post pr_write.cancel panel.Conversation panel.Reply panel.WriteReviewText panel.CancelReviewText | excluded | No GitHub conversation or thread reply composer. |
| pr.resolve pr.dismiss_review panel.Resolve panel.DismissReview | excluded | Cannot resolve GitHub threads or dismiss reviews. |
| pr.files view.PrDiff panel.Files github.Files | excluded | Local changes do not include GitHub Files Changed. |
| pr_diff.select pr_diff.focus pr_diff.close | excluded | Cannot open or focus a PR file diff. |
| pr_diff.up pr_diff.down pr_diff.fold | excluded | Local review navigation does not target GitHub diff rows. |
| pr_diff.viewed | excluded | No GitHub viewed-file state. |
| pr_diff.scope pr_diff.prev_commit pr_diff.next_commit | excluded | No per-commit or since-review GitHub comparison. |
| pr_diff.next_thread pr_diff.prev_thread | excluded | No navigation among inline GitHub threads. |
| pr_diff.open | excluded | No browser link for a PR file. |
| pr_diff.range pr_diff.range_up pr_diff.range_down | excluded | Selected local lines cannot anchor a GitHub review. |
| pr_diff.comment pr_diff.reply pr_diff.resolve | excluded | Cannot comment on PR lines or manage inline threads. |
| pr_diff.review pr_diff_write.approve pr_diff_write.request_changes pr_diff_write.review_comment | excluded | No GitHub review summary or verdict editor. |
| pr_diff_write.post pr_diff_write.cancel | excluded | Cannot submit or cancel a GitHub review edit. |
| pr_diff.delete_comment pr_diff.discard | excluded | Cannot remove pending GitHub comments or discard a review. |
