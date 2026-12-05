# mu-gui

Rules for any change to the desktop app. Principles: `DESIGN.md`, "Desktop app". User docs: `docs/desktop-app.md`; update it with behaviour changes.

- Visual design is the owner's call. Present options as rendered scenes (`skill://gui-sketch`), never as lists of numbers. Apple's HIG comes first and the TUI is a reference for behaviour only. The current look is decided: change it only with the owner.
- New or changed UI is sketched as `--shots` scenes and picked by the owner before it is built (`gui-sketch` skill).
- Done means run on the Mac and looked at (`gui-drive` skill), plus `scripts/gui-checks.sh` passing on Linux (`offload run -- …`) and on macOS (`offload run --os macos -- …`).
- Tests drive what a user does through the e2e harness (`src/e2e/`) over the real `mu`. No fixed sleeps; every wait is bounded.
- No `std::fs` or `Command` on the UI thread (`guard.rs` enforces it in debug builds) and no side effects in `render`.
- Usability rules are tests: `src/gates/` scans the shipped source (rules in `gates/rules.rs`) and lists `file:line: rule: text`; a line is excused only by `// gate: allow(<rule>) <reason>` on it or on the comment lines above. Use the `ux` types so the bad thing does not compile: `Note` (tone), `Refusal`/`Outcome` (why an action did nothing), `Confirmed` (only `ux::confirm`/`ux::ask`, the native alert, makes one; destructive steps take it), `press::pressable`/`disabled`/`tip` (the only clickable), `copy` (keys, durations, bytes, glossary), `secret::Secret`/`Entry` (a typed secret draws bullets only; its text leaves by `expose_for_send` in the functions `SECRET_SENDERS` lists).
- Limits stay constants in `crates/mu-front/src/limits.rs`.
- A wire change bumps `WIRE`, adds a history item in `crates/mu-base/src/wire.rs` and a line in `docs/remote-contracts.md`.
