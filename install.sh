#!/usr/bin/env bash
# One-line TinyBucket install + automated domain setup:
#   curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh | sudo bash
set -euo pipefail
REPO="pgwiz/tinybucket"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64) ASSET="tinybucket-linux-x86_64" ;;
  aarch64|arm64) ASSET="tinybucket-linux-aarch64" ;;
  *) echo "unsupported arch $ARCH - build from source: cargo build --release" >&2; exit 1 ;;
esac
TMP="$(mktemp -d)"
echo "Downloading $ASSET from $REPO latest release..."
curl -fsSL "https://github.com/$REPO/releases/latest/download/$ASSET" -o "$TMP/tinybucket"
curl -fsSL "https://github.com/$REPO/releases/latest/download/SHA256SUMS.txt" -o "$TMP/SHA256SUMS.txt" || true
if [ -s "$TMP/SHA256SUMS.txt" ]; then
  (cd "$TMP" && grep " $ASSET\$" SHA256SUMS.txt | sha256sum -c -)
fi
chmod +x "$TMP/tinybucket"
curl -fsSL "https://raw.githubusercontent.com/$REPO/main/deploy/tinybucket.service" -o "$TMP/tinybucket.service"
curl -fsSL "https://raw.githubusercontent.com/$REPO/main/deploy/install.sh" -o "$TMP/deploy-install.sh"
bash "$TMP/deploy-install.sh" "$TMP/tinybucket"
# Automated setup: select/link a domain + one-time setup PDF.
#   curl -fsSL .../install.sh | sudo bash -s -- --domain bucket.example.com --email you@example.com
#   TINYBUCKET_DOMAIN=bucket.example.com curl -fsSL .../install.sh | sudo bash
# With no domain and a terminal attached, setup.sh prompts for the domain.
if [ $# -gt 0 ] || [ -n "${TINYBUCKET_DOMAIN:-}" ] || [ -r /dev/tty ]; then
  curl -fsSL "https://raw.githubusercontent.com/$REPO/main/deploy/setup.sh" -o "$TMP/setup.sh" \
    && bash "$TMP/setup.sh" "$@" \
    || echo "Automated setup skipped/failed - run deploy/setup.sh --domain <domain> manually."
fi
