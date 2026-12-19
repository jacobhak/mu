# Desktop workflows on iPhone and iPad

Compare the [desktop guide](../desktop-app.md). **Adapted** means the mobile workflow differs; **deferred** means it still requires another client. The [action inventory](ios-actions.md) lists individual differences. PR checks compare it with the desktop registries, verify mobile references, and exercise transcript disclosure in the iPhone simulator.

| Workflow | Mobile coverage |
| --- | --- |
| Install and update | Adapted: opt-in Xcode builds. Distribution, automatic updates and host software maintenance are deferred. |
| Start, attach, observe, take control, detach and stop | Adapted: agents run on the SSH host and survive app exit. Only explicit lifecycle actions stop agents. |
| Search, resume and rename | Adapted: live list and recent directory history rather than a global session archive. |
| Profiles and accounts | Adapted: saved SSH endpoints with a mu profile and one device key. Host provider setup, OAuth and API key management are deferred. |
| Window layout, tiles and palette | Adapted: navigation stack on phones, agent switcher, two sessions or a side inspector on wide iPad. Desktop layout files, extra windows and launch handoff are deferred. |
| Text editing, transcript and keyboard | Adapted: folded tool cards with real input and output, compact JSON, rich replies with code blocks, find across blocks, per-block selection, multi-block Select, Copy and Quote, composer history, paging, prompt navigation and hardware key commands. Native text-range selection across blocks, the full reply picker and chord editing are deferred. |
| Commands and turn controls | Adapted: searchable commands and models, slash suggestions, host-expanded modes, custom prompts, skills, thinking selection, retry, queue, steer and interrupt. Terminal-only commands are deferred. |
| Pictures and documents | Adapted: Photos, camera, paste and Files input; bounded host file previews. Transcript Quick Look and drag-and-drop are deferred. |
| Questions, approvals and plans | Adapted: inline request controls, image and document viewer and confirmed web links. Opening arbitrary remote files in another app is deferred. |
| Live jobs and waiting agents | Adapted: foreground waiting indicators, haptics, job details and usage. Todo progress, job attention chips, recent job output (last 40 lines as the agent streams it) and stopping a running job are adapted. Full command output history, child transcripts and parked plans are deferred. |
| Remote agents | Adapted: SSH is the entry point; moving sessions, managing trusted destinations and upgrading remote software are deferred. |
| Change review | Adapted: branch or working tree diff, navigation between changes, selected excerpts with line numbers in the session draft, folder browser and file view. |
| GitHub | Deferred: linked references, pull request list, checks, threads, commits, files changed, comments, reviews, editing, merge and stack operations. |
| Notifications | Deferred: background delivery, scheduled prompts and GitHub notifications. |
| Host and client settings | Deferred: dependency management, web search, MCP, memory, roles and model sets, theme, notification preferences and configurable keybindings. |
