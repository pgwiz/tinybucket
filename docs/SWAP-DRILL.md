# v1.0 swap drill (phase 50)
Goal: run Dukani OTA + one backup workload on TinyBucket for a week and
compare cost/RAM/latency vs R2 before deciding primary vs mirror.

## Ready now
- Public TLS endpoint bucket.pgwiz.cloud (phase 22), virtual-host style (20)
- OTA dry-run proven (phase 21): publish order + manifest round-trip + Range
- `scripts/tb-swap-drill.py` measures put/get/range for APK-sized objects
- Backup agent + snapshots + restore drill (35/32/36/48)

## Drill week checklist (needs Peter's go - touches live OTA)
1. Point a *test* OTA channel publish script at TinyBucket (endpoint+keys).
2. Daily: `tb-swap-drill.py`, record RAM (`/healthz` rss_kb), latency from
   Kenya (phone download), errors in audit log.
3. Backup workload: nightly agent to TinyBucket + weekly restore drill.
4. Compare vs R2: cost (VPS flat vs R2 storage+egress), RAM (~4 MB),
   Kenya download speed (single VPS vs Cloudflare edge - expect R2 faster
   for public OTA; TinyBucket wins on ownership/cost for backups).
5. Decide: primary / mirror / emergency-swap-only. Rollback = flip
   endpoint+keys back to R2 (manifests are identical shape).
