#!/usr/bin/env python3
"""Telegram cold tier (phase 45). Chunked ENCRYPTED blobs to a private
channel via Bot API; index stays local. Bot limits ~50 MB upload /
20 MB download per file, so chunks are 19 MB. Never primary, never the
only copy. Env: TELEGRAM_BOT_TOKEN, TELEGRAM_CHAT_ID, TB_TIER_INDEX.
  tier-telegram.py put backup.tar.gz.tbenc
  tier-telegram.py get backup.tar.gz.tbenc ./restored.tbenc
"""
import json, os, sys, urllib.request, uuid

INDEX = os.environ.get("TB_TIER_INDEX", "./tier-index.json")
CHUNK = 19 << 20

def load_index():
    try: return json.load(open(INDEX))
    except Exception: return {}

def send_document(token, chat, name, data):
    boundary = uuid.uuid4().hex
    body = b""
    for field, value in [("chat_id", chat), ("caption", name)]:
        body += f"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n".encode()
    body += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; "
             f"filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").encode()
    body += data + f"\r\n--{boundary}--\r\n".encode()
    req = urllib.request.Request(f"https://api.telegram.org/bot{token}/sendDocument",
        data=body, method="POST",
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"})
    with urllib.request.urlopen(req, timeout=3600) as r:
        return json.loads(r.read())["result"]["document"]["file_id"]

def put(path):
    if not path.endswith(".tbenc"):
        sys.exit("Telegram tier is encrypted-only: encrypt first (tb-crypt.py)")
    token, chat = os.environ["TELEGRAM_BOT_TOKEN"], os.environ["TELEGRAM_CHAT_ID"]
    name = os.path.basename(path)
    chunks = []
    with open(path, "rb") as f:
        i = 0
        while True:
            data = f.read(CHUNK)
            if not data: break
            fid = send_document(token, chat, f"{name}.part{i:04d}", data)
            chunks.append({"part": i, "file_id": fid, "size": len(data)})
            print(f"chunk {i} {len(data)} bytes -> {fid[:16]}...")
            i += 1
    idx = load_index()
    idx[name] = {"tier": "telegram", "chunks": chunks, "size": os.path.getsize(path)}
    json.dump(idx, open(INDEX, "w"), indent=2)
    print(f"telegram put {name} in {len(chunks)} chunks")

def get(name, dest):
    token = os.environ["TELEGRAM_BOT_TOKEN"]
    entry = load_index().get(name)
    if not entry or entry.get("tier") != "telegram": sys.exit(f"{name} not in telegram index")
    with open(dest, "wb") as out:
        for chunk in sorted(entry["chunks"], key=lambda c: c["part"]):
            req = urllib.request.Request(
                f"https://api.telegram.org/bot{token}/getFile?file_id={chunk['file_id']}")
            with urllib.request.urlopen(req, timeout=60) as r:
                file_path = json.loads(r.read())["result"]["file_path"]
            with urllib.request.urlopen(
                    f"https://api.telegram.org/file/bot{token}/{file_path}", timeout=3600) as r:
                out.write(r.read())
    print(f"telegram get {name} -> {dest}")

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "put": put(sys.argv[2])
    elif cmd == "get": get(sys.argv[2], sys.argv[3])
    elif cmd == "list":
        for k, v in load_index().items(): print(k, v.get("tier"), v.get("size"))
    else: sys.exit(__doc__)
