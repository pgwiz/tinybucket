#!/usr/bin/env bash
# Build + publish a GitHub release with precompiled binary + checksums.
# Multi-platform (aarch64/windows/macos) builds run in CI - see
# docs/release-workflow.yml.example (needs workflow-scope token/browser upload).
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="$(grep -m1 '^version' backend/Cargo.toml | cut -d'"' -f2)"
export PATH="$HOME/.cargo/bin:$PATH"
(cd backend && cargo build --release)
mkdir -p dist
cp backend/target/release/tinybucket "dist/tinybucket-linux-$(uname -m)"
(cd dist && sha256sum tinybucket-* > SHA256SUMS.txt && cat SHA256SUMS.txt)
gh release create "v$VERSION" dist/tinybucket-* dist/SHA256SUMS.txt \
  --title "TinyBucket v$VERSION" \
  --notes "Precompiled Rust binary. Install: curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh | sudo bash" \
  || gh release upload "v$VERSION" dist/tinybucket-* dist/SHA256SUMS.txt --clobber
echo "released v$VERSION"
