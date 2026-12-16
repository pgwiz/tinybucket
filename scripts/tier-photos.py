#!/usr/bin/env python3
"""Google Photos sink (phase 44) - PHOTO BACKUPS ONLY, not a file store.
Limits (2025 API): upload + media created by this app only; cannot read the
user's whole library; no arbitrary files; quotas apply. Never primary,
never the only copy. Env: GPHOTOS_CLIENT_ID/SECRET/REFRESH_TOKEN.
  tier-photos.py put photo.jpg
"""
import json, os, sys, urllib.parse, urllib.request

def token():
    data = urllib.parse.urlencode({
        "client_id": os.environ["GPHOTOS_CLIENT_ID"],
        "client_secret": os.environ["GPHOTOS_CLIENT_SECRET"],
        "refresh_token": os.environ["GPHOTOS_REFRESH_TOKEN"],
        "grant_type": "refresh_token"}).encode()
    req = urllib.request.Request("https://oauth2.googleapis.com/token", data=data)
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read())["access_token"]

def put(path):
    if not path.lower().endswith((".jpg", ".jpeg", ".png", ".heic", ".mp4", ".mov")):
        sys.exit("Photos sink accepts media only - use Drive/Dropbox for files")
    tok = token()
    data = open(path, "rb").read()
    req = urllib.request.Request("https://photoslibrary.googleapis.com/v1/uploads",
        data=data, method="POST", headers={"Authorization": f"Bearer {tok}",
        "Content-Type": "application/octet-stream", "X-Goog-Upload-Protocol": "raw",
        "X-Goog-Upload-File-Name": os.path.basename(path)})
    with urllib.request.urlopen(req, timeout=3600) as r:
        upload_token = r.read().decode()
    body = json.dumps({"newMediaItems": [{"description": "TinyBucket photo backup",
        "simpleMediaItem": {"fileName": os.path.basename(path), "uploadToken": upload_token}}]}).encode()
    req = urllib.request.Request("https://photoslibrary.googleapis.com/v1/mediaItems:batchCreate",
        data=body, method="POST", headers={"Authorization": f"Bearer {tok}",
        "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        print(r.read().decode())

if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "put": put(sys.argv[2])
    else: sys.exit(__doc__)
