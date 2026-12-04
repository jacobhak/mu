---
name: gui-drive
description: Run the real desktop app on the LAN Mac, drive it with keys and clicks and look at screen captures. Use before calling a GUI change done, and for the real-window CPU measurement.
---

# Drive the real app on the Mac

Logic tests and scene renders do not see the screen; this does. It runs in the console session on `mac`, with a private home so nothing of the user's is touched. Never drive the user's own apps.

1. **Build the bundle** (macOS, through offload): `offload run --os macos --fetch dist/mu.app -- sh -c 'cargo build --release --locked -p mu-gui -p mu && scripts/package-gui.sh'`, then `rsync -a dist/mu.app mac:gui-drive/`.
2. **A private home.** `HOME` and `MU_HOME` under `~/gui-drive/run` on `mac`. The model is `scripts/fake-anthropic.py` on a loopback port, stored as `scripts/measure-sessions.sh` does it: `mu auth add anthropic --chat --base-url <url> --no-validate`, with the key on stdin. Leave `OMP_PROFILE`, `MU_PROFILE`, `ANTHROPIC_API_KEY` and `MU_GATEWAY_*` unset.
3. **Launch** with `open -n --env HOME=… --env MU_HOME=… ~/gui-drive/mu.app`.
4. **Before every key or click**, check that the frontmost process is `mu-gui` (`osascript` asking System Events for the frontmost process). Stop if it is not.
5. **Drive.** Keys with System Events `keystroke` and `key code`, clicks with `click at {x, y}`. Capture with `screencapture -x <file>`, `scp` the PNG back and read it.
6. **Tear down.** `mu agent stop` every agent that `mu agent list` shows under that `MU_HOME`, then quit the app.

The real-window CPU measurement is `scripts/measure-gui.sh` (it uses `scripts/gen-session.py` for its long session); run it from `~/gui-drive/` on `mac` as described in its header.
