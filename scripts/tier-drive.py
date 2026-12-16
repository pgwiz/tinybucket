#!/usr/bin/env python3
"""Google Drive tier (phase 42). Encrypted blobs only by default.
Env: GDRIVE_CLIENT_ID, GDRIVE_CLIENT_SECRET, GDRIVE_REFRESH_TOKEN,
     GDRIVE_FOLDER_ID (optional), TB_TIER_INDEX (default ./tier-index.json)
  tier-drive.py put backup.tar.gz.tbenc
  tier-drive.py get backup.tar.gz.tbenc ./restored.tbenc
  tier-drive.py list
OAuth: create a Google Cloud OAuth client (Drive API, scope drive.file),
obtain a refresh token once via the consent flow, store it in env/secret
manager - never in git. TinyBucket keeps the index; Drive is dumb blobs.
"""
import json, os, sys, urllib.parse, urllib.request

INDEX = os.environ.get("TB_TIER_INDEX", "./tier-index.json")

def token():
    data = urllib.parse.urlencode({
        "client_id": os.environ["GDRIVE_CLIENT_ID"],
        "client_secret": os.environ["GDRIVE_CLIENT_SECRET"],
        "refresh_token": os.environ["GDRIVE_REFRESH_TOKEN"],
        "grant_type": "refresh_token"}).encode()
    req = urllib.request.Request("https://oauth2.googleapis.com/token", data=data)
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read())["access_token"]

def load_index():
    try: return json.load(open(INDEX))
    except Exception: return {}

def save_index(idx): json.dump(idx, open(INDEX, "w"), indent=2)

def put(path):
    if not path.endswith(".tbenc") and "--allow-plain" not in sys.argv:
        sys.exit("refusing plaintext to external tier; encrypt first (tb-crypt.py) or --allow-plain")
    name = os.path.basename(path)
    meta = {"name": name}
    if os.environ.get("GDRIVE_FOLDER_ID"): meta["parents"] = [os.environ["GDRIVE_FOLDER_ID"]]
    # Resumable upload session
    req = urllib.request.Request(
        "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable",
        data=json.dumps(meta).encode(), method="POST",
        headers={"Authorization": f"Bearer {token()}", "Content-Type": "application/json",
                 "X-Upload-Content-Length": str(os.path.getsize(path))})
    with urllib.request.urlopen(req, timeout=60) as r:
        session = r.headers["Location"]
    data = open(path, "rb").read()
    req = urllib.request.Request(session, data=data, method="PUT",
        headers={"Content-Length": str(len(data))})
    with urllib.request.urlopen(req, timeout=3600) as r:
        file_id = json.loads(r.read())["id"]
    idx = load_index(); idx[name] = {"tier": "drive", "id": file_id, "size": len(data)}
    save_index(idx); print(f"drive put {name} id={file_id}")

def get(name, dest):
    idx = load_index()
    if name not in idx: sys.exit(f"{name} not in tier index")
    req = urllib.request.Request(
        f"https://www.googleapis.com/drive/v3/files/{idx[name]['id']}?alt=media",
        headers={"Authorization": f"Bearer {token()}"})
    with urllib.request.urlopen(req, timeout=3600) as r, open(dest, "wb") as f:
        while True:
            chunk = r.read(1 << 20)
            if not chunk: break
            f.write(chunk)
    print(f"drive get {name} -> {dest}")

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "put": put(sys.argv[2])
    elif cmd == "get": get(sys.argv[2], sys.argv[3])
    elif cmd == "list":
        for k, v in load_index().items(): print(k, v)
    else: sys.exit(__doc__)
