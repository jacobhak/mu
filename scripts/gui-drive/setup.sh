#!/usr/bin/env bash
# setup.sh: a fresh private run directory under ~/gui-drive/run for driving the app: its own HOME and MU_HOME, a fake
# model on loopback and a `here` remote (`mu remote` over a stand-in ssh that runs the command here). Writes
# run/launch.sh, which opens the app. Expects ~/gui-drive/{mu.app,scripts/} (the gui-drive skill puts them there).
set -eu
D=$HOME/gui-drive
R=$D/run
APP=$D/mu.app
MU=$APP/Contents/MacOS/mu
if [ -f "$R/fake.pid" ]; then kill "$(cat "$R/fake.pid")" 2>/dev/null || true; fi
rm -rf "$R"
mkdir -p "$R/home/agent" "$R/mu/gui" "$R/work/proj" "$R/work/other" "$R/bin"
unset OMP_PROFILE MU_PROFILE ANTHROPIC_API_KEY MU_GATEWAY_URL MU_GATEWAY_TOKEN
FAKE_ASK="$R/ask.json" python3 "$D/scripts/fake-anthropic.py" "$R/port" 0 "$R/req.log" 0 >/dev/null 2>&1 &
echo $! > "$R/fake.pid"
for _ in $(seq 40); do [ -s "$R/port" ] && break; sleep 0.2; done
URL=http://127.0.0.1:$(cat "$R/port")
export HOME=$R/home MU_HOME=$R/mu PI_CODING_AGENT_DIR=$R/home/agent
ln -s "$MU" "$R/bin/mu"
printf '#!/bin/sh\nfor last do :; done\nexec sh -c "%s"\n' "\$last" > "$R/bin/ssh"
chmod +x "$R/bin/ssh"
printf 'sk-fake' | "$MU" auth add anthropic --chat --base-url "$URL" --no-validate >/dev/null
printf '[sets.main]\ndefault = "anthropic/claude-sonnet-5-5"\n' > "$MU_HOME/models.toml"
printf '[remote.here]\nhost = "here"\n' > "$MU_HOME/config.toml"
echo "open -n --env PATH=$R/bin:/usr/bin:/bin:/usr/sbin:/sbin --env HOME=$HOME --env MU_HOME=$MU_HOME --env PI_CODING_AGENT_DIR=$PI_CODING_AGENT_DIR --env MU_SSH_PROGRAM=$R/bin/ssh $APP" > "$R/launch.sh"
echo "fake model at $URL; launch with: sh $R/launch.sh"
