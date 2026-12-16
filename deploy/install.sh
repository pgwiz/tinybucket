#!/usr/bin/env bash
# Install precompiled TinyBucket binary + systemd service. Run as root.
set -euo pipefail
BIN="${1:-./tinybucket}"
id tinybucket >/dev/null 2>&1 || useradd --system --home /var/lib/tinybucket --shell /usr/sbin/nologin tinybucket
install -m 0755 "$BIN" /usr/local/bin/tinybucket
mkdir -p /var/lib/tinybucket /etc/tinybucket
chown -R tinybucket:tinybucket /var/lib/tinybucket
if [ ! -f /etc/tinybucket/env ]; then
  ADMIN_KEY="$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
  cat > /etc/tinybucket/env <<ENV
ADDR=127.0.0.1:8420
DATA_DIR=/var/lib/tinybucket
ADMIN_KEY=$ADMIN_KEY
WORKERS=8
PUBLIC_HOST=${TINYBUCKET_DOMAIN:-localhost}
ENV
  chmod 600 /etc/tinybucket/env
  echo "Generated ADMIN_KEY in /etc/tinybucket/env (root only)"
fi
cp "$(dirname "$0")/tinybucket.service" /etc/systemd/system/tinybucket.service
systemctl daemon-reload
systemctl enable --now tinybucket
sleep 1
curl -s http://127.0.0.1:8420/healthz; echo
systemctl --no-pager status tinybucket | head -12
