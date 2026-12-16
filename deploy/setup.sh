#!/usr/bin/env bash
# TinyBucket automated setup: select a domain, link it (DNS check + nginx
# reverse proxy + optional Let's Encrypt), set PUBLIC_HOST, restart, and
# print a ONE-TIME setup-documentation PDF link (deleted after first
# download, 24h expiry). A copy is kept in /root/tinybucket-setup/ (0600).
#
#   sudo bash setup.sh --domain bucket.example.com --email you@example.com
#   TINYBUCKET_DOMAIN=bucket.example.com curl -fsSL .../install.sh | sudo bash
#   sudo bash setup.sh            # interactive: prompts for the domain
#   bash setup.sh --domain bucket.example.com --dry-run   # print plan only
set -euo pipefail

DOMAIN="${TINYBUCKET_DOMAIN:-}"
EMAIL="${TINYBUCKET_EMAIL:-}"
DASHBOARD="${TINYBUCKET_DASHBOARD:-}"
NO_TLS=0; DRY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --domain) DOMAIN="$2"; shift 2 ;;
    --email) EMAIL="$2"; shift 2 ;;
    --dashboard) DASHBOARD="$2"; shift 2 ;;
    --no-tls) NO_TLS=1; shift ;;
    --dry-run) DRY=1; shift ;;
    *) echo "unknown arg $1" >&2; exit 1 ;;
  esac
done

# --- select domain ---------------------------------------------------------
if [ -z "$DOMAIN" ]; then
  if [ -r /dev/tty ]; then
    printf 'Domain to link TinyBucket to (e.g. bucket.example.com): ' > /dev/tty
    read -r DOMAIN < /dev/tty
  else
    echo "No domain given. Re-run: sudo bash setup.sh --domain bucket.example.com" >&2
    exit 1
  fi
fi
DOMAIN="$(printf '%s' "$DOMAIN" | tr '[:upper:]' '[:lower:]' | sed 's#^https\?://##; s#/.*$##')"
if ! printf '%s' "$DOMAIN" | grep -Eq '^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$'; then
  echo "Invalid domain: $DOMAIN" >&2; exit 1
fi
echo "Linking TinyBucket to: https://$DOMAIN  (virtual-host buckets: https://<bucket>.$DOMAIN/<key>)"

# DNS check (warn only - DNS may still be propagating)
if command -v getent >/dev/null; then
  if getent hosts "$DOMAIN" >/dev/null 2>&1; then
    echo "DNS: $DOMAIN resolves -> $(getent hosts "$DOMAIN" | awk '{print $1}' | head -1)"
  else
    echo "WARNING: $DOMAIN does not resolve yet. Add a DNS-only A/AAAA record"
    echo "         $DOMAIN and *.$DOMAIN -> this server, then re-run setup."
  fi
fi

NGINX_CONF="/etc/nginx/sites-available/tinybucket-$DOMAIN"
read -r -d '' VHOST <<EOF || true
# TinyBucket automated setup for $DOMAIN
server {
    listen 80;
    listen [::]:80;
    server_name $DOMAIN *.$DOMAIN;
    client_max_body_size 0;
    location / {
        proxy_pass http://127.0.0.1:8420;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_request_buffering off;
        proxy_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
    }
}
EOF

if [ "$DRY" = 1 ]; then
  echo "--- dry run: would write $NGINX_CONF ---"; printf '%s\n' "$VHOST"
  echo "--- would set PUBLIC_HOST=$DOMAIN in /etc/tinybucket/env, restart tinybucket,"
  echo "    certbot for $DOMAIN (unless --no-tls), then print one-time PDF link:"
  echo "    https://$DOMAIN/setup/<one-time-token>  (deleted after first download)"
  exit 0
fi
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }

# --- link domain: PUBLIC_HOST + nginx --------------------------------------
mkdir -p /etc/tinybucket
touch /etc/tinybucket/env; chmod 600 /etc/tinybucket/env
if grep -q '^PUBLIC_HOST=' /etc/tinybucket/env; then
  sed -i "s|^PUBLIC_HOST=.*|PUBLIC_HOST=$DOMAIN|" /etc/tinybucket/env
else
  echo "PUBLIC_HOST=$DOMAIN" >> /etc/tinybucket/env
fi

if command -v nginx >/dev/null; then
  mkdir -p /etc/nginx/sites-available /etc/nginx/sites-enabled
  printf '%s\n' "$VHOST" > "$NGINX_CONF"
  ln -sf "$NGINX_CONF" "/etc/nginx/sites-enabled/tinybucket-$DOMAIN"
  nginx -t && systemctl reload nginx
  echo "nginx linked: $DOMAIN + *.$DOMAIN -> 127.0.0.1:8420"
else
  printf '%s\n' "$VHOST" > "/etc/tinybucket/nginx-$DOMAIN.conf"
  echo "nginx not installed - vhost saved to /etc/tinybucket/nginx-$DOMAIN.conf"
  echo "Install nginx (or Caddy) and enable it, or point your proxy at 127.0.0.1:8420."
fi

# --- TLS (apex domain; wildcard needs DNS-01, documented in the PDF) -------
if [ "$NO_TLS" = 0 ] && command -v certbot >/dev/null && command -v nginx >/dev/null; then
  if [ -n "$EMAIL" ]; then
    certbot --nginx -d "$DOMAIN" --non-interactive --agree-tos -m "$EMAIL" --redirect \
      || echo "certbot failed (DNS not ready?) - re-run setup once DNS resolves."
  else
    echo "No --email given: skipping Let's Encrypt. Re-run with --email you@example.com"
  fi
fi

systemctl restart tinybucket 2>/dev/null || true
for i in 1 2 3 4 5; do curl -fsS http://127.0.0.1:8420/healthz >/dev/null 2>&1 && break; sleep 1; done
curl -fsS http://127.0.0.1:8420/healthz; echo

# --- one-time setup PDF -----------------------------------------------------
ADMIN_KEY="$(grep '^ADMIN_KEY=' /etc/tinybucket/env | cut -d= -f2-)"
gen_link() {
  curl -fsS -X POST http://127.0.0.1:8420/api/admin/setup-link \
    -H "Authorization: Bearer $ADMIN_KEY" -H 'Content-Type: application/json' \
    -d "{\"domain\":\"$DOMAIN\",\"dashboard\":\"$DASHBOARD\"}"
}
RESP="$(gen_link)"
ONE_TIME="$(printf '%s' "$RESP" | sed -n 's/.*"one_time_url":"\([^"]*\)".*/\1/p')"
# Restricted-folder copy via a second one-time link (consumed locally).
mkdir -p /root/tinybucket-setup; chmod 700 /root/tinybucket-setup
COPY_PATH="$(gen_link | sed -n 's/.*"one_time_path":"\([^"]*\)".*/\1/p')"
curl -fsS "http://127.0.0.1:8420$COPY_PATH" -o "/root/tinybucket-setup/tinybucket-setup-$DOMAIN.pdf"
chmod 600 "/root/tinybucket-setup/tinybucket-setup-$DOMAIN.pdf"

echo
echo "=============================================================="
echo " TinyBucket linked: https://$DOMAIN"
echo " Setup documentation PDF (ONE-TIME link, deleted after"
echo " first download, expires in 24h):"
echo "   $ONE_TIME"
echo " Copy kept at: /root/tinybucket-setup/tinybucket-setup-$DOMAIN.pdf"
echo "=============================================================="
