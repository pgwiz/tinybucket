# TinyBucket — 50-Phase Research & Build Plan

Goal: a custom, minimal, low-RAM R2/S3-like backup service Peter owns end to end —
Rust precompiled binary backend, TypeScript + Anime.js dashboard on Vercel — that can
**temporarily swap in for Cloudflare R2** (same S3 clients, same publish scripts, just a
different endpoint + keys), and later link consumer storage (Google Drive/Photos,
Dropbox, MEGA, Telegram) as extra backup tiers behind the same bucket API.

## What "S3 defaults" means (research summary)

The common feature set every S3/R2/MinIO/Garage user assumes:

- **Buckets** with globally-unique-ish names, create/head/delete, list.
- **Objects** by key (slash = prefix, not folders), ETag, Content-Type, size, modified.
- **SigV4 auth** (header + presigned query), access key id/secret, region `auto` on R2.
- **Path-style and virtual-host-style** addressing. R2 publish scripts and boto3/aws-cli
  must work by only changing endpoint + keys.
- **ListObjectsV2** with prefix/delimiter/continuation-token, CommonPrefixes.
- **Multipart upload** (initiate/part/complete/abort), parts ≥5 MB in real S3.
- **Range GET**, HEAD, copy object, multi-object delete.
- **Versioning** (enable/suspend, version ids, delete markers, list versions).
- **Public vs private buckets**, presigned URLs for private sharing.
- **CORS** rules so browser dashboards can talk to it.
- Later defaults: lifecycle rules, object lock/retention, tagging, metadata
  (`x-amz-meta-*`), bucket policies, ACLs (legacy), encryption at rest (SSE),
  event notifications, replication, static website hosting, storage classes.

## External storage tiers (later, honest constraints)

- **Google Drive**: real API + OAuth, good backup tier. Quotas apply.
- **Google Photos**: API is upload + own-app media only since 2025 changes; not a
  general file store. Treat as photo-backup sink only, never primary.
- **Dropbox**: real API, OAuth, chunked upload sessions. Good tier.
- **MEGA**: no official public API for this; unofficial clients break and ToS risk.
  Research-only until a supported route exists.
- **Telegram**: Bot API file limit ~20 MB download / 50 MB upload per file via bots;
  chunking into a private channel works for small backups, MTProto user sessions raise
  ToS/account-risk. Optional cold tier with chunking + encryption, never primary.
- Rule for all tiers: encrypt client-side before upload, TinyBucket keeps the index,
  external tier is dumb blob storage. Never store the only copy there.

## The 50 phases

### Foundation (done in v0.1 unless noted)
1. ✅ Rust single binary, filesystem storage, streaming I/O, ~4 MB RAM.
2. ✅ Buckets CRUD + list with object/byte counts.
3. ✅ Scoped access keys (read/write/readwrite per bucket), secret shown once.
4. ✅ JSON API for dashboard + own presigned URLs (HMAC, expiry).
5. ✅ Range GET/HEAD, ETag (SHA-256), content types.
6. ✅ Multipart upload (JSON API style).
7. ✅ S3 SigV4 header auth (path-style), region `auto`.
8. ✅ S3 presigned query URLs (boto3-compatible).
9. ✅ S3 ListBuckets / HeadBucket / CreateBucket / DeleteBucket.
10. ✅ S3 ListObjectsV2 prefix/delimiter/continuation-token.
11. ✅ S3 Put/Get/Head/Delete/Copy object, multi-object delete.
12. ✅ S3 multipart (uploads/partNumber/complete/abort XML).
13. ✅ Object versioning: enable/suspend, version ids, delete markers, list versions.
14. ✅ Public-read bucket toggle.
15. ✅ CORS for browser dashboard.
16. ✅ TypeScript + Anime.js dashboard (buckets, objects, keys, upload w/ multipart,
    presigned links, versioning/public toggles, RAM stats).
17. ✅ systemd deploy on oracle-51, localhost first, measured RSS.
18. ✅ Vercel frontend deploy.
19. ✅ boto3 e2e proving R2-swap shape (publish APK-style object, range, presign).
20. ✅ Virtual-host-style addressing (`bucket.host/key`) + wildcard TLS.

### R2-swap hardening
21. ✅ Point Dukani OTA publish script at TinyBucket in a dry run; diff manifests.
22. ✅ Public endpoint with TLS (Caddy/nginx + domain), rate limits, request logs.
23. ✅ Cache-Control / immutable headers passthrough for OTA artefacts.
24. ✅ `aws-cli` + rclone compatibility test matrix in CI.
25. ✅ Object metadata `x-amz-meta-*` store/return.
26. ✅ Object tagging (put/get/delete tagging).
27. ✅ Lifecycle rules: expire old versions, abort stale multipart, transition tier.
28. ✅ Bucket policies (JSON, deny-by-default, public prefix rules).
29. ✅ Per-key quotas + usage accounting (bytes, requests).
30. ✅ Audit log (who/what/when) with rotation.

### Backup-app features
31. ✅ Client-side encryption option (age/XChaCha) before upload, key never on server.
32. ✅ Snapshot manifests: named backup sets, restore point listing.
33. ✅ Deduplication by content hash across buckets.
34. ✅ Compression option (zstd) per bucket.
35. ✅ Scheduled backup agent (folders/DB dumps → bucket, retention keep-N).
36. ✅ Restore CLI: list snapshots, restore file/folder, verify checksums.
37. ✅ Integrity scrubber: periodic hash verify, report bit-rot.
38. ✅ Object lock / retention (WORM) for ransomware-resistant backups.
39. ✅ Replication to a second TinyBucket (VPS → VPS), async, resumable.
40. ✅ Webhooks/event notifications on put/delete.

### External storage tiers
41. ✅ Storage backend trait: local FS / external tier, per-bucket placement.
42. ✅ Google Drive tier (OAuth, chunked resumable upload, encrypted blobs).
43. ✅ Dropbox tier (upload sessions, encrypted blobs).
44. ✅ Google Photos sink for photo backups only (documented limits).
45. ✅ Telegram cold tier: chunked encrypted blobs to private channel, index local.
46. ✅ MEGA research spike: supported API/ToS verdict before any code.
47. ✅ Tiering policy: hot local → warm Drive/Dropbox → cold Telegram, lifecycle-driven.
<<<<<<< HEAD
48. ⬜ Restore-from-tier drill + tier health checks in dashboard.
=======
48. ✅ Restore-from-tier drill + tier health checks in dashboard.
>>>>>>> main

### Release & ops
49. ✅ GitHub Releases: precompiled binaries (linux x86_64/aarch64, windows, macos)
    + checksums, one-line install script.
50. 🟡 v1.0 swap drill (tooling + runbook ready; one-week live drill needs Peter go): run Dukani OTA + one backup workload on TinyBucket for a week,
    compare cost/RAM/latency vs R2, decide primary vs mirror.

## Non-goals
- Not a MinIO clone; no clustering/consensus until replication (phase 39) proves need.
- No Docker requirement: one binary + systemd.
- No storing plaintext secrets anywhere except `keys.json` (0600) on the server,
  required for SigV4 verification — same model as MinIO/Garage.
