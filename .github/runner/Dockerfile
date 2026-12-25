# ARC runner image for mu's CI: the upstream runner, plus a linker, Rust and `gh`
# (the release job publishes with it; a hosted runner used to supply it), and the tools
# scripts/ci-checks.sh would otherwise skip: shellcheck, jq, node and cargo-deny.
#
# Build from the repo root, so the toolchain comes from rust-toolchain.toml and
# cannot drift from the one jobs use:
#
#   docker build -f .github/runner/Dockerfile -t <registry>/arc-mu-runner:latest .
# arm64 (offload's arm64 base): build the same on an arm64 host and tag it arc-mu-runner-arm64:latest.
#
# The base is the same Ubuntu 24.04 as the hosted ubuntu-24.04 runner.
FROM ghcr.io/actions/actions-runner:latest

USER root
# No -sys crate for mu itself links OpenSSL or needs cmake, so cc, ld and
# pkg-config are the whole native toolchain. The desktop app's GPUI stack (crates/mu-gui, checked by
# scripts/gui-checks.sh) links these: fontconfig, Wayland, xkbcommon, Vulkan and the XCB libraries. Its headless
# scene renders (`mu-gui --shots`) need a Vulkan driver, mesa's software one (lavapipe), as the runner has no GPU,
# and fonts, which GPUI's Linux text system matches by family name (`DejaVu Sans`, `DejaVu Sans Mono`).
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential pkg-config gh shellcheck jq nodejs pigz \
       libfontconfig-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libx11-xcb-dev \
       libxcb1-dev libxcb-xkb-dev mesa-vulkan-drivers fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*

# cargo-deny and sccache have no apt package: release binaries, checked against their published digests.
ARG CARGO_DENY_VERSION=0.22.2
RUN case "$(uname -m)" in \
      x86_64) arch=x86_64; sha=9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf ;; \
      aarch64) arch=aarch64; sha=e35a08517fd126a360361b316af76fbbbb55e608ce765010a9b5a537851b80fd ;; \
      *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; \
    esac \
    && curl -fsSL -o /tmp/cargo-deny.tar.gz \
      "https://github.com/EmbarkStudios/cargo-deny/releases/download/${CARGO_DENY_VERSION}/cargo-deny-${CARGO_DENY_VERSION}-${arch}-unknown-linux-musl.tar.gz" \
    && echo "${sha}  /tmp/cargo-deny.tar.gz" | sha256sum --check --quiet \
    && tar -xzf /tmp/cargo-deny.tar.gz -C /usr/local/bin --strip-components=1 \
      "cargo-deny-${CARGO_DENY_VERSION}-${arch}-unknown-linux-musl/cargo-deny" \
    && rm /tmp/cargo-deny.tar.gz

ARG SCCACHE_VERSION=0.21.0
RUN case "$(uname -m)" in \
      x86_64) arch=x86_64; sha=178e37c0b0d48f8f95f72b6ea9e1f2c1327be93822dc98de36d25c851dc65c80 ;; \
      aarch64) arch=aarch64; sha=3665b29aa28a6bf40eb13cbc559a0597822d3cf6c868015de1dacd8372266918 ;; \
      *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; \
    esac \
    && curl -fsSL -o /tmp/sccache.tar.gz \
      "https://github.com/mozilla/sccache/releases/download/v${SCCACHE_VERSION}/sccache-v${SCCACHE_VERSION}-${arch}-unknown-linux-musl.tar.gz" \
    && echo "${sha}  /tmp/sccache.tar.gz" | sha256sum --check --quiet \
    && tar -xzf /tmp/sccache.tar.gz -C /usr/local/bin --strip-components=1 \
      "sccache-v${SCCACHE_VERSION}-${arch}-unknown-linux-musl/sccache" \
    && rm /tmp/sccache.tar.gz

ARG NEXTEST_VERSION=0.9.154
RUN case "$(uname -m)" in \
      x86_64) arch=x86_64; sha=20e8811cceb5e48aadaec635b5f8429933d358ab701891f2eebb31a8e1c080a1 ;; \
      aarch64) arch=aarch64; sha=175cfa276c1a5f13e26ea45ff75fed7e97e22b38d06bcd1dd0645d9c420c6358 ;; \
      *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; \
    esac \
    && curl -fsSL -o /tmp/cargo-nextest.tar.gz \
      "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/cargo-nextest-${NEXTEST_VERSION}-${arch}-unknown-linux-musl.tar.gz" \
    && echo "${sha}  /tmp/cargo-nextest.tar.gz" | sha256sum --check --quiet \
    && tar -xzf /tmp/cargo-nextest.tar.gz -C /usr/local/bin cargo-nextest \
    && rm /tmp/cargo-nextest.tar.gz

# Entrypoint that trusts the cluster CA (for in-cluster MinIO) alongside system CAs and starts sccache
# before launching the runner. Setting RUSTC_WRAPPER=sccache also makes cc-rs wrap C builds (tree-sitter, ring).
RUN printf '%s\n' \
      '#!/usr/bin/env bash' \
      'set -euo pipefail' \
      'if [ -n "${SCCACHE_BUCKET:-}" ] && command -v sccache >/dev/null 2>&1; then' \
      '  if [ -r /var/run/secrets/kubernetes.io/serviceaccount/ca.crt ]; then' \
      '    cat /etc/ssl/certs/ca-certificates.crt /var/run/secrets/kubernetes.io/serviceaccount/ca.crt > /tmp/ca-bundle.crt' \
      '    export SSL_CERT_FILE=/tmp/ca-bundle.crt' \
      '  fi' \
      '  export RUSTC_WRAPPER=sccache' \
      '  export SCCACHE_IDLE_TIMEOUT=0' \
      '  sccache --start-server || true' \
      'fi' \
      'exec /home/runner/run.sh "$@"' \
      > /usr/local/bin/arc-entrypoint.sh \
    && chmod +x /usr/local/bin/arc-entrypoint.sh

USER runner
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
ENV PATH=/home/runner/.cargo/bin:$PATH

WORKDIR /home/runner
# rustup reads this, then it goes, so the image has no default toolchain and a
# job's checkout supplies the pinned one.
COPY --chown=runner:runner rust-toolchain.toml .
RUN rustup toolchain install \
    && rustup component add rustfmt clippy rustc-codegen-cranelift-preview \
    && rm rust-toolchain.toml
