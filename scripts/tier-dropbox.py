#!/usr/bin/env python3
"""Dropbox tier (phase 43). Encrypted blobs only by default.
Env: DROPBOX_ACCESS_TOKEN (OAuth, files.content.write/read),
     DROPBOX_FOLDER (default /tinybucket), TB_TIER_INDEX.
  tier-dropbox.py put backup.tar.gz.tbenc
  tier-dropbox.py get backup.tar.gz.tbenc ./restored.tbenc
Chunked upload sessions (8 MB chunks) so large blobs resume cleanly.
"""
import json, os, sys, urllib.request

INDEX = os.environ.get("TB_TIER_INDEX", "./tier-index.json")
FOLDER = os.environ.get("DROPBOX_FOLDER", "/tinybucket")
CHUNK = 8 << 20

def api(host, path, token, arg, data=b""):
    req = urllib.request.Request(f"https://{host}.dropboxapi.com/2/{path}", data=data,
        method="POST", headers={"Authorization": f"Bearer {token}",
        "Dropbox-API-Arg": json.dumps(arg), "Content-Type": "application/octet-stream"})
    with urllib.request.urlopen(req, timeout=3600) as r: return r.read()

def load_index():
    try: return json.load(open(INDEX))
    except Exception: return {}

def put(path):
    if not path.endswith(".tbenc") and "--allow-plain" not in sys.argv:
        sys.exit("refusing plaintext to external tier; encrypt first or --allow-plain")
    token = os.environ["DROPBOX_ACCESS_TOKEN"]
    name = os.path.basename(path)
    size = os.path.getsize(path)
    with open(path, "rb") as f:
        first = f.read(CHUNK)
        session = json.loads(api("content", "files/upload_session/start", token,
                                 {"close": False}, first))["session_id"]
        offset = len(first)
        while offset < size:
            chunk = f.read(CHUNK)
            last = offset + len(chunk) >= size
            if last:
                api("content", "files/upload_session/finish", token,
                    {"cursor": {"session_id": session, "offset": offset},
                     "commit": {"path": f"{FOLDER}/{name}", "mode": "overwrite"}}, chunk)
            else:
                api("content", "files/upload_session/append_v2", token,
                    {"cursor": {"session_id": session, "offset": offset}, "close": False}, chunk)
            offset += len(chunk)
        if size <= CHUNK:
            api("content", "files/upload_session/finish", token,
                {"cursor": {"session_id": session, "offset": offset},
                 "commit": {"path": f"{FOLDER}/{name}", "mode": "overwrite"}}, b"")
    idx = load_index(); idx[name] = {"tier": "dropbox", "path": f"{FOLDER}/{name}", "size": size}
    json.dump(idx, open(INDEX, "w"), indent=2)
    print(f"dropbox put {name} ({size} bytes)")

def get(name, dest):
    token = os.environ["DROPBOX_ACCESS_TOKEN"]
    data = api("content", "files/download", token, {"path": f"{FOLDER}/{name}"})
    open(dest, "wb").write(data)
    print(f"dropbox get {name} -> {dest}")

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "put": put(sys.argv[2])
    elif cmd == "get": get(sys.argv[2], sys.argv[3])
    elif cmd == "list":
        for k, v in load_index().items(): print(k, v)
    else: sys.exit(__doc__)
