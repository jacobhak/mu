# Self-hosted iOS notifications

Push is optional. Run one `mu-push` per user and network. A phone can enroll with both work and private brokers; neither broker needs a route to the other. `mu-push` supports **Web Push (PWA)** (no paid Apple Developer account required) and/or Apple's **APNs sandbox** for a development-signed app. No mu account or inbound connection to a phone or harness is needed.

## What gets sent

The harness publishes automatically, independently of `[notify]`, `notify_command` and model output. Each enrolled device gets alerts for all sessions publishing to that broker:

- **A session needs your attention** when input is pending.
- **A session is now idle** when the turn, requests and background work (including subagents) have all finished. Opening an idle session doesn't count.

Only recent activity in the focused session suppresses that session's alerts. Clients report focus and interaction to the harness, not to the broker. Focus loss clears presence; terminals without focus reporting rely on recent input. `MU_PUSH_PRESENCE_SECS` on the harness sets the timeout (1–86400 seconds, default 180). When the last client leaves or times out, a still-pending request alerts once. Suppressed idle transitions aren't replayed. Clients older than wire 61 can't report presence.

The broker sees event type, session ID, configured source, registration IDs and push targets (Web Push subscriptions or APNs tokens). It sends generic text and opaque registration and event IDs, not the host, source, session ID, transcript or question. This isn't end-to-end encryption. Tapping the alert opens the native app (directly for APNs, or via `mu://push` from the PWA) and uses the saved SSH connection to resolve the target and open live state, not to authorize an action. If the network is unavailable, switch networks and retry. Event lookup expires after 24 hours.

Delivery is best effort. A live harness retries a failed publication with the same event ID and cancels retries when state changes. There is no persistent queue: exiting the harness can lose a pending alert. An alert already handed to Apple can arrive after the session changes.

## Broker setup

Build `cargo build --release --locked -p mu-push`. Run `target/release/mu-push` as a dedicated service user. Put the SQLite database in a persistent private directory. Use an HTTPS reverse proxy on the same host, forwarding `/` (for Web Push PWA + `/web/` + `/v1/`) or `/v1/` (APNs only) to the loopback listener. Preserve the Authorization header, disable request body and credential logging, limit request rates, and use a certificate trusted by publishing hosts, SSH hosts, and your phone (e.g. Tailscale HTTPS `*.ts.net` or Let's Encrypt). Allow outbound HTTPS to `web.push.apple.com` (for Web Push) and/or `api.sandbox.push.apple.com` with HTTP/2 (for APNs).

Configure `[web_push]`, `[apns]`, or both (at least one is required). Generate a VAPID private key once with:

```sh
(umask 077 && mu-push generate-vapid-key > /run/secrets/mu-push-vapid)
```

Example `broker.toml`:

```toml
listen = "127.0.0.1:8787"
database = "/var/lib/mu-push/devices.sqlite"
enroll_secret_file = "/run/secrets/mu-push-enrollment"

[web_push]
subject = "mailto:you@example.com"
vapid_key_file = "/run/secrets/mu-push-vapid"
# Optional; defaults to MU_PUSH_URL from the SSH host during pairing.
public_url = "https://push.example.com"

# Optional: add [apns] if you have a paid Apple Developer account.
# [apns]
# topic = "org.example.mu"
# team_id = "YOUR_TEAM_ID"
# key_id = "YOUR_KEY_ID"
# key_file = "/run/secrets/mu-push.p8"

[[publisher]]
name = "gateway"
secret_file = "/run/secrets/mu-push-local"

[[publisher]]
name = "workers"
source = "cluster"
secret_file = "/run/secrets/mu-push-workers"
```

Use a separate random bearer credential per publisher and another for enrollment (e.g. 32 random bytes encoded as hex in each file). Restrict secret files to their owner (`chmod 600`). Map each publisher to the **exact session source name** the enrolled SSH gateway uses, omitting `source` for the gateway itself.

```sh
mu-push --config broker.toml serve
mu-push --config broker.toml list
mu-push --config broker.toml revoke REGISTRATION_UUID
mu-push generate-vapid-key
```

## Hosts and devices

Set `MU_PUSH_URL` to the broker's HTTPS base URL (without `/v1`) in the service or login environment. Set `MU_PUSH_TOKEN_FILE` on each publishing harness to the path of its own bearer credential. Include both variables and provision that credential inside remote pods if they should publish. No Apple keys or enrollment credentials belong in those pods.

On the SSH enrollment host, make `MU_PUSH_URL` and `MU_PUSH_ENROLL_FILE` available to noninteractive SSH commands. `mu push` reads one JSON request on stdin for enrollment, token refresh, Web Push pairing, removal or resolution. Anyone with access to the enrollment credential can register a device; protect the SSH account accordingly. Separate file paths don't isolate processes running as the same OS user.

See the [iOS device instructions](../ios/README.md) for signing. Enable notifications on the saved SSH connection for each broker. Reconnect to refresh a changed device token. Explicitly disable notifications before deleting the connection, or use the broker's `revoke` command if the phone is unavailable. Revocation is independent of SSH key removal.
