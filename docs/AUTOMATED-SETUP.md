# TinyBucket automated setup

One command installs the precompiled release, lets you **select a domain**,
**links that domain** to the service, and gives you a **setup documentation
PDF for that linked domain** through a **one-time link** (deleted after the
first download, 24-hour expiry). A copy is kept in the restricted folder
`/root/tinybucket-setup/` (0600).

## Install + link a domain

```bash
curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh \
  | sudo bash -s -- --domain bucket.example.com --email you@example.com
```

Or with env vars, or interactively (prompts for the domain):

```bash
TINYBUCKET_DOMAIN=bucket.example.com TINYBUCKET_EMAIL=you@example.com \
  curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh | sudo bash

curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh | sudo bash
# -> Domain to link TinyBucket to (e.g. bucket.example.com):
```

Already installed? Link/change the domain any time:

```bash
sudo bash deploy/setup.sh --domain bucket.example.com --email you@example.com
bash deploy/setup.sh --domain bucket.example.com --dry-run   # print plan only
```

## What the automated setup does

1. Validates the domain and checks DNS (warns if it does not resolve yet —
   add DNS-only A/AAAA records for `bucket.example.com` and
   `*.bucket.example.com` pointing at the server, then re-run).
2. Sets `PUBLIC_HOST=<domain>` in `/etc/tinybucket/env` (virtual-host
   buckets: `https://<bucket>.<domain>/<key>`).
3. Writes and enables an nginx vhost (`<domain>` + `*.<domain>` →
   `127.0.0.1:8420`, unlimited body size, buffering off, 3600s timeouts).
   No nginx? The vhost is saved to `/etc/tinybucket/nginx-<domain>.conf`.
4. With `--email` and certbot present: Let's Encrypt for the domain via
   nginx. Wildcard TLS for virtual-host buckets needs DNS-01:
   `certbot certonly --dns-cloudflare -d '*.bucket.example.com' -d bucket.example.com`
   (documented in the PDF too).
5. Restarts TinyBucket, verifies `/healthz`, then generates the setup PDF.

## One-time setup PDF

The PDF is tailored to the linked domain: endpoint, health URL,
virtual-host/path-style URLs, dashboard, admin key, S3/R2-swap settings,
boto3 example, GitHub-secrets method, DNS/TLS notes, server paths.

- Printed at the end of setup: `https://<domain>/setup/<one-time-token>`
- **Accessible once** — the file is deleted before the response is sent;
  a second visit returns 404. Unused links expire after 24 hours (410).
- Only the token's SHA-256 is stored on disk
  (`DATA_DIR/setup/<sha256>.pdf`, 0600); the token is never logged.
- Copy kept in `/root/tinybucket-setup/tinybucket-setup-<domain>.pdf` (0600).
- Regenerate any time (admin): `POST /api/admin/setup-link {"domain":"..."}`
  returns a fresh one-time link. Treat the PDF as secret — it contains the
  admin key. If the key is ever shown/shared, flag + rotate it
  (only flagged keys can rotate; the old key dies immediately).
