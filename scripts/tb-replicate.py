#!/usr/bin/env python3
"""TinyBucket replication (phase 39): async, resumable VPS -> VPS copy.
Env: TB_SRC_ENDPOINT, TB_SRC_TOKEN, TB_DST_ENDPOINT, TB_DST_TOKEN, TB_BUCKET
     TB_DST_BUCKET (default same). Re-runs skip objects whose etag already
     matches on the destination, so an interrupted run resumes cheaply.
Cron: */15 * * * *  .../tb-replicate.py
"""
import json, os, sys, urllib.request

SRC = os.environ.get("TB_SRC_ENDPOINT", "").rstrip("/")
DST = os.environ.get("TB_DST_ENDPOINT", "").rstrip("/")
BUCKET = os.environ.get("TB_BUCKET", "")
DST_BUCKET = os.environ.get("TB_DST_BUCKET", BUCKET)

def call(ep, token, method, path, data=None, ctype="application/octet-stream"):
    req = urllib.request.Request(ep + path, data=data, method=method,
        headers={"Authorization": f"Bearer {token}", "Content-Type": ctype})
    with urllib.request.urlopen(req, timeout=3600) as r: return r.read()

def objects(ep, token, bucket):
    raw = call(ep, token, "GET", f"/api/buckets/{bucket}/objects")
    return {o["key"]: o for o in json.loads(raw)["objects"]}

def main():
    if not (SRC and DST and BUCKET): sys.exit(__doc__)
    src_token, dst_token = os.environ.get("TB_SRC_TOKEN", ""), os.environ.get("TB_DST_TOKEN", "")
    src = objects(SRC, src_token, BUCKET)
    try: dst = objects(DST, dst_token, DST_BUCKET)
    except Exception: dst = {}
    copied = skipped = 0
    for key, meta in sorted(src.items()):
        if dst.get(key, {}).get("etag") == meta["etag"]:
            skipped += 1; continue
        data = call(SRC, src_token, "GET", f"/api/buckets/{BUCKET}/objects/{key}")
        call(DST, dst_token, "PUT", f"/api/buckets/{DST_BUCKET}/objects/{key}",
             data, meta.get("content_type") or "application/octet-stream")
        copied += 1; print(f"replicated {key} ({meta['size']} bytes)")
    print(f"done: copied={copied} skipped={skipped} total={len(src)}")

if __name__ == "__main__": main()
