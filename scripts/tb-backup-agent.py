#!/usr/bin/env python3
"""TinyBucket scheduled backup agent (phase 35).

Env: TB_ENDPOINT (https://bucket.pgwiz.cloud), TB_TOKEN (admin key or
keyid.secret), TB_BUCKET, TB_KEEP (snapshots to keep, default 7),
TB_ENCRYPT_KEY (optional .tbenc key file - encrypt before upload).

  tb-backup-agent.py /srv/app /var/backups/db.sql
Cron example:  30 2 * * *  TB_ENDPOINT=... TB_TOKEN=... TB_BUCKET=backups \
  /opt/tinybucket/scripts/tb-backup-agent.py /srv/app
Each run uploads one tar.gz per path under backups/<host>/<date>/ and
creates a snapshot manifest; older snapshots beyond TB_KEEP are pruned.
"""
import datetime, os, socket, subprocess, sys, tarfile, tempfile, urllib.request, json

EP = os.environ.get("TB_ENDPOINT", "http://127.0.0.1:8420").rstrip("/")
TOKEN = os.environ.get("TB_TOKEN", "")
BUCKET = os.environ.get("TB_BUCKET", "backups")
KEEP = int(os.environ.get("TB_KEEP", "7"))

def api(method, path, data=None, ctype="application/json"):
    req = urllib.request.Request(EP + path, data=data, method=method,
        headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": ctype})
    with urllib.request.urlopen(req, timeout=3600) as r:
        return json.loads(r.read() or b"{}")

def main(paths):
    if not TOKEN: sys.exit("TB_TOKEN required")
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    host = socket.gethostname()
    for path in paths:
        name = os.path.basename(os.path.abspath(path)) or "root"
        with tempfile.NamedTemporaryFile(suffix=".tar.gz", delete=False) as t:
            archive = t.name
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(path, arcname=name)
        upload, key_suffix = archive, ".tar.gz"
        enc_key = os.environ.get("TB_ENCRYPT_KEY")
        if enc_key:
            upload = archive + ".tbenc"; key_suffix += ".tbenc"
            subprocess.run([os.path.join(os.path.dirname(__file__), "tb-crypt.py"),
                            "encrypt", enc_key, archive, upload], check=True)
        key = f"backups/{host}/{stamp}/{name}{key_suffix}"
        with open(upload, "rb") as f: data = f.read()
        res = api("PUT", f"/api/buckets/{BUCKET}/objects/{key}", data, "application/gzip")
        print(f"uploaded {key} size={res.get('size')} etag={res.get('etag','')[:12]}")
        os.unlink(archive)
        if upload != archive: os.unlink(upload)
    snap = api("POST", f"/api/buckets/{BUCKET}/snapshots",
               json.dumps({"name": f"{host}-{stamp}", "prefix": f"backups/{host}/{stamp}/"}).encode())
    print(f"snapshot {snap['id']} objects={len(snap['objects'])} bytes={snap['total_bytes']}")
    snaps = api("GET", f"/api/buckets/{BUCKET}/snapshots")["snapshots"]
    mine = [s for s in snaps if (s.get("name") or "").startswith(host + "-")]
    for old in mine[:-KEEP] if KEEP > 0 else []:
        api("DELETE", f"/api/buckets/{BUCKET}/snapshots/{old['id']}")
        print(f"pruned snapshot {old['id']}")

if __name__ == "__main__":
    if len(sys.argv) < 2: sys.exit(__doc__)
    main(sys.argv[1:])
