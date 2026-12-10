#!/usr/bin/env bash
# Usage: setup.sh   Idempotent. Sets up the nightly release tagger timer on this machine.
set -euo pipefail
if [ $# -gt 0 ]; then
  echo "unknown argument: $1" >&2
  exit 2
fi

command -v gh > /dev/null || { echo "setup.sh: gh is required" >&2; exit 1; }
command -v jq > /dev/null || { echo "setup.sh: jq is required" >&2; exit 1; }

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RELEASE_DIR="${RELEASE_DIR:-$HOME/.mu/release}"
CLONE="${CLONE:-$RELEASE_DIR/mu}"
REPO=jacobhak/mu
mkdir -p "$RELEASE_DIR"

# Private gitconfig (the unit sets GIT_CONFIG_GLOBAL to it), so a user-level
# url.insteadOf https->ssh rewrite can't make unattended runs hang on ssh-agent.
cat > "$RELEASE_DIR/gitconfig" <<EOC
[credential "https://github.com"]
	helper =
	helper = !$(command -v gh) auth git-credential
EOC

if [ ! -d "$CLONE/.git" ]; then
  GIT_CONFIG_GLOBAL="$RELEASE_DIR/gitconfig" GIT_TERMINAL_PROMPT=0 \
    git clone "https://github.com/$REPO.git" "$CLONE"
fi
git -C "$CLONE" remote set-url origin "https://github.com/$REPO.git"

mkdir -p "$HOME/.config/systemd/user"
cp "$here"/systemd/* "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now mu-release-tag.timer

if [ "$(loginctl show-user "$USER" -p Linger 2>/dev/null || true)" != "Linger=yes" ]; then
  echo "warning: lingering is off, timers only run while you are logged in. Run: loginctl enable-linger $USER" >&2
fi
echo "release tagger set up ($REPO)"
