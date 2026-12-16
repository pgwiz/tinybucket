#!/usr/bin/env python3
"""End-to-end test for TinyBucket. Usage: BASE=http://127.0.0.1:8420 ADMIN_KEY=... python3 scripts/e2e.py"""
import hashlib, json, os, sys, urllib.request, urllib.error

BASE = os.environ.get("BASE", "http://127.0.0.1:8420").rstrip("/")
ADMIN = os.environ.get("ADMIN_KEY", "test-admin")

def req(method, path, body=None, headers=None, raw=False):
    data = body if isinstance(body, (bytes, type(None))) else json.dumps(body).encode()
    r = urllib.request.Request(BASE + path, data=data, method=method)
    for k, v in (headers or {}).items():
        r.add_header(k, v)
    if isinstance(body, dict):
        r.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(r) as resp:
            payload = resp.read()
            return resp.status, resp.headers, payload if raw else json.loads(payload or b"{}")
    except urllib.error.HTTPError as e:
        payload = e.read()
        return e.code, e.headers, payload if raw else json.loads(payload or b"{}")

admin = {"Authorization": f"Bearer {ADMIN}"}
fails = []
def check(name, cond, extra=""):
    print(("PASS" if cond else "FAIL"), name, extra)
    if not cond:
        fails.append(name)

s, _, h = req("GET", "/healthz")
check("health", s == 200 and h["ok"], f"rss={h.get('rss_kb')}KB")
s, _, _ = req("POST", "/api/buckets", {"name": "backups"}, admin)
check("create bucket", s == 201)
s, _, k = req("POST", "/api/keys", {"bucket": "backups", "permission": "readwrite"}, admin)
check("create key", s == 201 and k["secret"])
key = {"X-Access-Key-Id": k["id"], "X-Access-Key-Secret": k["secret"]}

payload = b"hello tinybucket " * 1000
s, _, up = req("PUT", "/api/buckets/backups/objects/db/dump.sql", payload,
               {**key, "Content-Type": "text/plain"})
check("put object", s == 201 and up["size"] == len(payload)
      and up["etag"] == hashlib.sha256(payload).hexdigest())
s, hdrs, data = req("GET", "/api/buckets/backups/objects/db/dump.sql", headers=key, raw=True)
check("get object", s == 200 and data == payload)
s, hdrs, data = req("GET", "/api/buckets/backups/objects/db/dump.sql",
                     headers={**key, "Range": "bytes=6-15"}, raw=True)
check("range get", s == 206 and data == payload[6:16]
      and hdrs.get("Content-Range") == f"bytes 6-15/{len(payload)}")
s, _, _ = req("GET", "/api/buckets/backups/objects/db/dump.sql", raw=True)
check("unauth denied", s == 403)

s, _, p = req("POST", "/api/presign",
               {"method": "GET", "bucket": "backups", "key": "db/dump.sql", "expires_in": 600}, key)
check("presign", s == 200 and "sig=" in p["url"])
s, _, data = req("GET", p["url"], raw=True)
check("presigned get", s == 200 and data == payload)
s, _, _ = req("GET", p["url"][:-2] + "00", raw=True)
check("presigned tamper denied", s == 403)

# Multipart: 3 parts out of order upload
parts_data = [b"A" * 5000, b"B" * 5000, b"C" * 1234]
s, _, mp = req("POST", "/api/buckets/backups/multipart",
                {"key": "big/archive.tar", "content_type": "application/x-tar"}, key)
check("multipart init", s == 201)
uid = mp["upload_id"]
for n in (2, 1, 3):
    s, _, part = req("PUT", f"/api/multipart/{uid}/parts/{n}", parts_data[n - 1], key)
    check(f"part {n}", s == 200 and part["size"] == len(parts_data[n - 1]))
s, _, done = req("POST", f"/api/multipart/{uid}/complete", {"parts": [1, 2, 3]}, key)
joined = b"".join(parts_data)
check("multipart complete", s == 201 and done["size"] == len(joined)
      and done["etag"] == hashlib.sha256(joined).hexdigest())
s, _, data = req("GET", "/api/buckets/backups/objects/big/archive.tar", headers=key, raw=True)
check("multipart object bytes", data == joined)

s, _, lst = req("GET", "/api/buckets/backups/objects?prefix=db/", headers=key)
check("list prefix", s == 200 and len(lst["objects"]) == 1)
s, _, stats = req("GET", "/api/stats", headers=admin)
check("stats", s == 200 and stats["objects"] >= 2, f"rss={stats.get('rss_kb')}KB bytes={stats.get('bytes')}")
s, _, _ = req("DELETE", f"/api/keys/{k['id']}", headers=admin)
check("revoke key", s == 200)
s, _, _ = req("GET", "/api/buckets/backups/objects/db/dump.sql", headers=key, raw=True)
check("revoked key denied", s == 403)

print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)
