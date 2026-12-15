---
name: gui-drive
description: Run the real desktop app on the LAN Mac, drive it with keys and clicks and look at screen captures. Use before calling a GUI change done, and for the real-window CPU measurement.
---

# Drive the real app on the Mac

Logic tests and scene renders do not see the screen; this does. It runs in the console session of the `gui` user on the Mac (ssh host `mac-gui`), with a private home so nothing of the user's is touched. Never drive the user's own apps.

1. **Build the bundle** (macOS, through offload, as the `offload` user): `offload run --os macos --fetch dist/mu.app --fetch target/release/mu-remote -- sh -c 'cargo build --release --workspace --locked && scripts/build-mcp-http.sh build && scripts/package-gui.sh'`. Deploy: `rsync -a --delete dist/mu.app/ mac-gui:gui-drive/mu.app/`, `scp target/release/mu-remote mac-gui:gui-drive/`, `rsync -a scripts/ mac-gui:gui-drive/scripts/`.
2. **A private home.** `ssh mac-gui 'bash ~/gui-drive/scripts/gui-drive/restart.sh'` stops what runs, sets up `HOME` and `MU_HOME` under `~/gui-drive/run` (the fake model `scripts/fake-anthropic.py` on loopback, a `here` remote through mu-remote's local adapter, as `setup.sh` there does it), opens the app and brings it to the front. Leave `OMP_PROFILE`, `MU_PROFILE`, `ANTHROPIC_API_KEY` and `MU_GATEWAY_*` unset.
3. **Before every key or click**, the frontmost process must be `mu-gui`; `scripts/gui-drive/d.sh` checks it and stops when it is not.
4. **Drive** with `ssh mac-gui 'bash ~/gui-drive/scripts/gui-drive/d.sh <action>'`: `raise`, `click X Y`, `type TEXT`, `key return|escape|tab|up|down|delete`, `shot NAME`. `shot` captures the app's window only, as `~/gui-drive/NAME.png` at 1700 px wide, and X Y are pixels of such an image. `scp` the PNG back and read it. Clicks are CGEvent mouse events (System Events `click at` does not reach GPUI). Wait about 5 s after a launch before clicking: the remote listing arrives from a poll.
5. **Tear down.** `mu agent stop` every agent that `mu agent list` shows under that `MU_HOME`, quit the app, and kill the fake model (`run/fake.pid`).

One-time setup on the Mac, by the user, because it needs their password or the GUI: `scripts/setup-mac-gui.sh` of the `dev-vm-setup` repo (the `gui` user with screen lock off), logging `gui` in once at the login window, and `/usr/libexec/sshd-keygen-wrapper` under Screen Recording and Accessibility (System Settings > Privacy & Security; "Device Control and Data Access" on recent macOS). A locked or logged-out console has no frontmost app to type into and nothing on screen to capture. Display sleep can stay enabled: `scripts/gui-drive/` and `scripts/measure-gui.sh` wake and hold the display awake on demand (`caffeinate -d -i -u`). With FileVault on, a reboot needs the disk password and a new login of `gui` by hand. `scripts/measure-gui.sh` exits 2 with a message when the console is locked.

The real-window CPU measurement is `scripts/measure-gui.sh` (it uses `scripts/gen-session.py` for its long session): `ssh mac-gui 'cd ~/gui-drive && bash scripts/measure-gui.sh mu.app'`.
