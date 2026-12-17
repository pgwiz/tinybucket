# TinyBucket

Custom minimal **R2/S3-like backup storage** — one precompiled **Rust binary**
(~920 KB, ~4 MB RAM), filesystem storage, plus a **TypeScript + Anime.js**
dashboard deployed on Vercel.

Built so it can **temporarily swap in for Cloudflare R2**: existing S3 clients
(boto3, aws-cli, rclone, OTA publish scripts) keep working by changing only the
endpoint and keys.

## Features (v0.2.4, phases 1-50 + public library)

- Buckets, scoped access keys (read/write/readwrite), public-read toggle
- **Object versioning** — enable/suspend, version ids, delete markers, list versions
- **S3-compatible API (SigV4, path-style)**: list/create/head/delete bucket,
  put/get/head/delete/copy object, multi-delete, ListObjectsV2
  (prefix/delimiter/continuation), multipart upload, presigned URLs
- JSON API for the dashboard, own HMAC presigned URLs
- Range GET, ETag = SHA-256, streaming I/O (never loads a whole file in RAM)
- CORS for the browser dashboard
- **Public visual library** — browse public buckets like a library at
  `/library`, `/library/<bucket>/<folder>`, a browser visit to a public
  bucket/folder URL, the short Dukani shelf `/dukani`, and each public
  bucket's own address (e.g. `https://dukani-pos-ota.bucket.pgwiz.cloud/`
  is the Dukani POS library root): folders,
  latest release, every version grouped by platform (Android / Windows /
  Linux / macOS), search + platform filter, download + copy link.
  Private buckets/prefixes never appear; S3 clients still get XML and
  exact object URLs still download. JSON: `GET /api/library[/<bucket>]`
- Dashboard: buckets/objects/keys, multipart upload with progress,
  presigned download links, versioning/public toggles, live backend RAM
- Virtual-host + path-style, Cache-Control, metadata, tagging, lifecycle,
  bucket policies, per-key quotas/usage, audit log with rotation
- Backup app: client-side encryption, snapshots, dedup (hardlinks),
  per-bucket gzip compression, backup agent, restore CLI, integrity
  scrubber, object lock/WORM + legal hold, replication, webhooks
- External tiers (encrypted blobs, index stays local): Google Drive,
  Dropbox, Google Photos sink, Telegram cold tier; MEGA researched and
  rejected (no official API/ToS risk - docs/MEGA-RESEARCH.md)
- Tiering policy planner, tier health, restore drill, swap-drill tooling

Roadmap: [docs/ROADMAP-50-PHASES.md](docs/ROADMAP-50-PHASES.md) — 50 phases
including Google Drive/Photos, Dropbox, MEGA research, Telegram cold tier.

## Run the backend

```bash
cd backend && cargo build --release
ADMIN_KEY='change-me-long-random' DATA_DIR=/var/lib/tinybucket \
  ADDR=127.0.0.1:8420 ./target/release/tinybucket
```

Env: `ADDR` (default `127.0.0.1:8420`), `DATA_DIR` (default `./data`),
`ADMIN_KEY` (required for admin endpoints), `SIGNING_SECRET` (optional,
auto-generated into `DATA_DIR/signing_secret`), `WORKERS` (default 8).

systemd unit + install script: [deploy/](deploy/).

## Swap R2 → TinyBucket (temporary)

Anywhere a script uses R2's S3 endpoint, change:

| Setting | R2 | TinyBucket |
|---|---|---|
| Endpoint | `https://<account>.r2.cloudflarestorage.com` | `https://<your-host>` |
| Region | `auto` | `auto` |
| Access key id | R2 token id | TinyBucket key id (`tb_…`) or `admin` |
| Secret | R2 token secret | TinyBucket key secret |
| Addressing | virtual-host/path | **path-style** |

boto3 example:

```python
import boto3
from botocore.config import Config
s3 = boto3.client("s3", endpoint_url="https://bucket.example.com", region_name="auto",
    aws_access_key_id="tb_…", aws_secret_access_key="…",
    config=Config(signature_version="s3v4", s3={"addressing_style": "path"}))
s3.upload_file("dukani-pos.apk", "ota-updates", "mobile/dukani-pos-latest.apk")
```

Honest limits vs R2: no edge cache/CDN, single VPS bandwidth. Path-style and
virtual-host both work. Keep R2 primary for public OTA until the phase-50
swap drill week proves Kenya download speeds; TinyBucket is the owned
backup/mirror and emergency swap.

## API quick reference

JSON API (Bearer admin key or `X-Access-Key-Id`/`X-Access-Key-Secret`):

```
GET    /healthz
GET    /library                           public visual library (HTML)
GET    /library/<bucket>/<folder>         browse a public bucket visually
GET    /dukani[/<folder>]                 Dukani POS downloads shelf
GET    https://<bucket>.<host>/           that public bucket library root
GET    /api/library[/<bucket>]?prefix=    public library JSON
GET    /api/stats                         (admin)
GET|POST /api/buckets                     (admin create)
DELETE /api/buckets/:name?force=1         (admin)
GET|PUT  /api/buckets/:name/versioning    {enabled, public_read}
GET    /api/buckets/:name/versions?prefix=
GET|POST /api/keys                        (admin)  DELETE /api/keys/:id
POST   /api/keys/:id/flag                 (admin)  {flagged} — mark shown/shared
POST   /api/keys/:id/rotate               (admin)  flagged keys only, new secret gen+1
GET    /api/admin/key-status              (admin)  flagged/generation, no secret
POST   /api/admin/flag-key                (admin)  {flagged}
POST   /api/admin/rotate-key              (admin)  flagged admin key only, new key gen+1
POST   /api/admin/setup-link              (admin)  {domain} -> one-time setup PDF link
GET    /setup/<token>                     one-time setup PDF, deleted after download
POST   /api/presign                       {method,bucket,key,expires_in}
PUT|GET|HEAD|DELETE /api/buckets/:b/objects/<key>?versionId=
GET    /api/buckets/:b/objects?prefix=
POST   /api/buckets/:b/multipart          {key, content_type}
PUT    /api/multipart/:id/parts/:n
POST   /api/multipart/:id/complete        {parts:[1,2,3]}
DELETE /api/multipart/:id
```

S3 API: same operations at `/<bucket>/<key>` with SigV4.

## Tests

```bash
cd backend && cargo test --release
ADDR=127.0.0.1:18420 DATA_DIR=/tmp/tb ADMIN_KEY=test-admin ./target/release/tinybucket &
BASE=http://127.0.0.1:18420 ADMIN_KEY=test-admin python3 ../scripts/e2e.py
BASE=http://127.0.0.1:18420 ADMIN_KEY=test-admin python3 ../scripts/s3_e2e.py  # needs boto3
```

## Security notes

- `keys.json` (0600) stores access-key secrets because SigV4 verification needs
  them — same model as MinIO/Garage. Protect `DATA_DIR`, run behind TLS.
- Admin key is a bearer secret; rotate by changing env + restart.
- Presigned URLs expire; versioning delete markers protect against accidents.

## Frontend

```bash
cd frontend && npm install && npm run build   # Vite + TypeScript + Anime.js
```

Deploy `frontend/` to Vercel (root directory `frontend`, framework Vite).
The dashboard asks for backend endpoint + admin key, stored in browser only.

MIT licensed.

## Public install (precompiled, server-ready)

One line on any Linux x86_64 server (downloads the latest GitHub
Release binary, verifies SHA-256, installs systemd service, generates
the admin key into `/etc/tinybucket/env`, root-only 0600):

```bash
curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh | sudo bash
curl -s http://127.0.0.1:8420/healthz
sudo grep ADMIN_KEY /etc/tinybucket/env   # your admin key, keep secret
```

Automated setup (select domain, link it, one-time setup PDF):
[docs/AUTOMATED-SETUP.md](docs/AUTOMATED-SETUP.md)

```bash
curl -fsSL https://raw.githubusercontent.com/pgwiz/tinybucket/main/install.sh \
  | sudo bash -s -- --domain bucket.example.com --email you@example.com
# links domain (nginx + PUBLIC_HOST + TLS), prints ONE-TIME setup PDF link
# https://bucket.example.com/setup/<token> - deleted after first download
```

Dashboard: deploy `frontend/` to
Vercel (root directory `frontend`) and connect with your endpoint +
admin key. Live reference deployment: backend
`https://bucket.pgwiz.cloud`, dashboard
https://tinybucket-theta.vercel.app/.

## Backup/OTA key -> GitHub Actions secrets (public method)

Never put the admin key in CI. Create a **scoped key** for one bucket
(dashboard Keys, or `POST /api/keys {"bucket":"my-bucket","permission":"readwrite"}`),
then store it as GitHub Actions secrets — piped, never printed:

```bash
printf '%s' "$KEY_ID"     | gh secret set TINYBUCKET_ACCESS_KEY_ID     --repo OWNER/REPO
printf '%s' "$KEY_SECRET" | gh secret set TINYBUCKET_SECRET_ACCESS_KEY --repo OWNER/REPO
printf '%s' 'https://bucket.example.com' | gh secret set TINYBUCKET_ENDPOINT --repo OWNER/REPO
printf '%s' 'my-bucket'                  | gh secret set TINYBUCKET_BUCKET   --repo OWNER/REPO
# repeat with --env production if the workflow uses an environment
```

Or in the browser: repo Settings -> Secrets and variables -> Actions
-> New repository secret. Workflows read them as
`${{ secrets.TINYBUCKET_* }}` in the publish step `env:` block.
If a key is ever shown/shared, flag it (`POST /api/keys/:id/flag`)
and rotate — only flagged keys can rotate, old secret dies instantly.
