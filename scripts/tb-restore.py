#!/usr/bin/env python3
"""TinyBucket restore CLI (phase 36). Env: TB_ENDPOINT, TB_TOKEN, TB_BUCKET.
  tb-restore.py list
  tb-restore.py restore <snapshot-id> <dest-dir> [--decrypt-key backup.key]
Downloads every object in the snapshot, verifies SHA-256 against the
manifest etag, decrypts .tbenc when a key is given, extracts .tar.gz.
"""
import hashlib, json, os, subprocess, sys, tarfile, urllib.request

EP = os.environ.get("TB_ENDPOINT", "http://127.0.0.1:8420").rstrip("/")
TOKEN = os.environ.get("TB_TOKEN", "")
BUCKET = os.environ.get("TB_BUCKET", "backups")

def get(path):
    req = urllib.request.Request(EP + path, headers={"Authorization": f"Bearer {TOKEN}"})
    with urllib.request.urlopen(req, timeout=3600) as r: return r.read()

def main():
    if not TOKEN: sys.exit("TB_TOKEN required")
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "list":
        for s in json.loads(get(f"/api/buckets/{BUCKET}/snapshots"))["snapshots"]:
            print(s["id"], s.get("name"), s["objects"], "objects", s["total_bytes"], "bytes")
    elif cmd == "restore":
        snap_id, dest = sys.argv[2], sys.argv[3]
        key = sys.argv[sys.argv.index("--decrypt-key") + 1] if "--decrypt-key" in sys.argv else None
        os.makedirs(dest, exist_ok=True)
        snap = json.loads(get(f"/api/buckets/{BUCKET}/snapshots/{snap_id}"))
        for o in snap["objects"]:
            data = get(f"/api/buckets/{BUCKET}/objects/{o['key']}?versionId={o['version_id']}")
            digest = hashlib.sha256(data).hexdigest()
            if digest != o["etag"]:
                sys.exit(f"CHECKSUM MISMATCH {o['key']}: {digest} != {o['etag']}")
            local = os.path.join(dest, os.path.basename(o["key"]))
            open(local, "wb").write(data)
            print(f"ok {o['key']} sha256 verified")
            if local.endswith(".tbenc"):
                if not key: sys.exit(f"{local} is encrypted - pass --decrypt-key")
                plain = local[:-6]
                subprocess.run([os.path.join(os.path.dirname(__file__), "tb-crypt.py"),
                                "decrypt", key, local, plain], check=True)
                local = plain
            if local.endswith(".tar.gz"):
                with tarfile.open(local) as tar: tar.extractall(dest, filter="data")
                print(f"extracted {local}")
    else:
        sys.exit(__doc__)

if __name__ == "__main__": main()
