#!/usr/bin/env python3
"""v1.0 swap drill measurements (phase 50).
Compares TinyBucket vs R2-shaped endpoint: put/get/range latency + throughput
for an APK-sized object. Env: TB_ENDPOINT, TB_TOKEN, TB_BUCKET,
R2_ENDPOINT/R2_TOKEN/R2_BUCKET (optional, S3 SigV4 via boto3 if present).
Run daily during the drill week; append results to the drill log.
"""
import hashlib, json, os, time, urllib.request

def bench_json(ep, token, bucket, size=15 << 20):
    payload = os.urandom(size)
    key = "drill/swap-bench.bin"
    def call(method, path, data=None, headers=None):
        req = urllib.request.Request(ep + path, data=data, method=method,
            headers={"Authorization": f"Bearer {token}", **(headers or {})})
        t = time.time()
        with urllib.request.urlopen(req, timeout=600) as r: body = r.read()
        return body, time.time() - t
    _, put_s = call("PUT", f"/api/buckets/{bucket}/objects/{key}", payload)
    data, get_s = call("GET", f"/api/buckets/{bucket}/objects/{key}")
    assert hashlib.sha256(data).hexdigest() == hashlib.sha256(payload).hexdigest()
    part, range_s = call("GET", f"/api/buckets/{bucket}/objects/{key}",
                         headers={"Range": "bytes=0-1048575"})
    assert len(part) == 1 << 20
    call("DELETE", f"/api/buckets/{bucket}/objects/{key}")
    return {"put_MBps": round(size / put_s / 1e6, 2), "get_MBps": round(size / get_s / 1e6, 2),
            "range_1MB_s": round(range_s, 3), "size_MB": round(size / 1e6, 1)}

if __name__ == "__main__":
    out = {"ts": int(time.time()), "tinybucket": bench_json(
        os.environ.get("TB_ENDPOINT", "http://127.0.0.1:8420"),
        os.environ["TB_TOKEN"], os.environ.get("TB_BUCKET", "backups"))}
    print(json.dumps(out, indent=2))
