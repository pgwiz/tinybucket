#!/usr/bin/env python3
"""Restore drill (phase 48): proves backup -> snapshot -> restore -> verify.
Env: TB_ENDPOINT, TB_TOKEN, TB_BUCKET.
Uploads a random test object, snapshots it, downloads via the snapshot
manifest, verifies SHA-256, runs the scrubber, cleans up. Run weekly;
a backup you have not restored is a hope, not a backup.
For external tiers, run the same flow with tier-*.py put/get + tb-crypt.
"""
import hashlib, json, os, sys, urllib.request

EP = os.environ.get("TB_ENDPOINT", "http://127.0.0.1:8420").rstrip("/")
TOKEN = os.environ.get("TB_TOKEN", "")
BUCKET = os.environ.get("TB_BUCKET", "backups")

def call(method, path, data=None, ctype="application/json"):
    req = urllib.request.Request(EP + path, data=data, method=method,
        headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": ctype})
    with urllib.request.urlopen(req, timeout=600) as r: return r.read()

def main():
    if not TOKEN: sys.exit("TB_TOKEN required")
    payload = os.urandom(1 << 20)
    key = "drill/test-object.bin"
    call("PUT", f"/api/buckets/{BUCKET}/objects/{key}", payload, "application/octet-stream")
    snap = json.loads(call("POST", f"/api/buckets/{BUCKET}/snapshots",
                           json.dumps({"name": "drill", "prefix": "drill/"}).encode()))
    entry = [o for o in snap["objects"] if o["key"] == key][0]
    data = call("GET", f"/api/buckets/{BUCKET}/objects/{key}?versionId={entry['version_id']}")
    assert hashlib.sha256(data).hexdigest() == entry["etag"] == hashlib.sha256(payload).hexdigest(), "mismatch"
    scrub = json.loads(call("POST", "/api/admin/scrub", json.dumps({"bucket": BUCKET}).encode()))
    print(f"drill ok: snapshot={snap['id']} bytes={len(data)} scrub checked={scrub['checked']} corrupt={len(scrub['corrupt'])}")
    call("DELETE", f"/api/buckets/{BUCKET}/objects/{key}")
    call("DELETE", f"/api/buckets/{BUCKET}/snapshots/{snap['id']}")

if __name__ == "__main__": main()
