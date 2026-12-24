---
name: ux-review
description: Independently judge a rendered mu workflow before accepting a user-visible iOS, desktop or terminal change. Also use when asked for a visual or UX review.
---

# Visual acceptance

This review is separate from CI. If you can't capture the workflow or get an independent reviewer, report what is missing and leave visual acceptance open.

1. Drive the task from its entry point through the outcome. Include the neighbouring screen and a constrained state (narrow width, large text or keyboard). Use realistic data, including long content and active work. Keep uncropped, legible captures in workflow order. Use an isolated profile, never private content without permission.
   - iOS: `offload run --os macos --fetch ios/build/uitest/screenshots -- ios/scripts/uitest.sh iphone <test-class-or-method>`; use `ipad` and `uitest-ipad` for tablet layouts.
   - Desktop: use `skill://gui-drive`. Supplement the live window with `--shots` for hard-to-reach states.
   - Terminal: capture the running terminal at normal and narrow sizes. If using a cell dump as additional evidence, preserve spaces and viewport dimensions; it cannot establish contrast or glyph rendering.
2. Give **one fresh `@vision` task agent** only the captures, the user's task in neutral terms and the “Client interfaces” principles from `DESIGN.md`. Use neutral filenames. Do not send the diff, bug report, rationale, test expectations or suggested fixes. Use this prompt:

   > On iOS, text passing behind the floating jump-to-latest arrow is intentional. A frame showing that alone is not a finding. Still flag evidence of content that cannot scroll clear, blocked controls or misplaced UI. If the captures suggest an obstruction but cannot establish it, specify what to check in the running app.
   >
   > Inspect only these captures in order. Don't look at source, history or other sessions. As a product designer, would you ship this workflow? Trace what the user sees and does. Examine each screen separately, including edges, content hierarchy, competing controls, readability and use of space. Compare screens: what is redundant, misplaced or missing? What would you remove? For each finding give the capture, location, visible evidence, user impact and smallest correction. Separate blockers from polish. Before rejecting, reopen each cited capture and verify that the conflicting elements are app UI visible together in that frame. State what cannot be judged from the evidence. Return accept, reject or insufficient evidence. Don't infer behaviour from a still image or quote private content.

3. Record that first verdict before explaining the implementation. Check the evidence against each individual capture. Distinguish the app's own controls from nested screenshots and conversation text: a message describing a defect isn't visual evidence of it. Verify findings in the running client. For behaviour the captures cannot establish, exercise the actual journey (including the host for host-backed actions). A sample response or a button's existence isn't proof. Add a reusable layout or behaviour check for reproducible failures.
4. Replace inadequate captures, fix confirmed blockers and have the same reviewer check the affected sequence again. Stop after two rechecks or on a repeated failure; report unresolved blockers rather than claiming completion. Escalate product choices to the owner. Report the verdict, captures and journey results separately from code review and CI.
