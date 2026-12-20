# Desktop transcript outline

The transcript is a projection of `AgentView`, not a second event log. A stored entry, a visible row and a rendered line are different units. For example, two reads and a search can be one visible row, and a single expanded command can occupy several lines. See [Browse Transcript](../desktop-app.md) for the controls.

## From a call to a row

`mu_front::block::present` adapts calls, results and jobs to a `Presentation` shared with iOS. Activity, subject, state and facts describe the compact row. The original `ToolBlock` values supply details, including commands, diffs, markdown and images. A header or count is a fact about a call, not another call. Unknown tools can still show a label and retained text. A terminal taking input needs its own surface.

`views/transcript/outline.rs` groups work between messages. Prompts and replies are individual rows, not group headings. Consecutive calls can form a work group, with nested exploration or single-job groups. An exploration-only run has a specific heading rather than two levels with identical contents. A job name is a grouping key, not evidence that the job succeeded or failed. In particular a wait can end while the child keeps running.

## Selection and identity

The virtual list and transcript cursor use the same visible rows. A `RowId` combines an anchor block with its role: a work group and its first tool can share a block but must not share a mark. A row’s layout can change without changing its identity. Ancestors let the cursor and scroll position return to a visible heading when a subtree closes.

Group summaries and source blocks serve different purposes. Copying a marked heading uses the summary even if the group is open. Copying the subtree walks retained sources, not the visible rows, so folding does not change the result or duplicate intermediate headings. The projection cannot recover discarded output; copying never reruns a tool.
