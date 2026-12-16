#!/usr/bin/env python3
"""TinyBucket client-side encryption (phase 31).

Encrypt files BEFORE upload so the server only ever stores ciphertext.
AES-256-CTR via openssl + HMAC-SHA256 encrypt-then-MAC. The key file
(64 hex chars = 32 bytes) never leaves the client.

  tb-crypt.py keygen backup.key
  tb-crypt.py encrypt backup.key plain.tar plain.tar.tbenc
  tb-crypt.py decrypt backup.key plain.tar.tbenc plain.tar
"""
import hashlib, hmac, json, os, subprocess, sys, tempfile

def load_key(path):
    raw = open(path).read().strip()
    key = bytes.fromhex(raw)
    if len(key) != 32:
        sys.exit("key file must be 64 hex chars (32 bytes); use keygen")
    return key

def mac_key(key): return hashlib.sha256(b"tinybucket-mac" + key).digest()

def openssl_ctr(key, iv, src, dst, decrypt=False):
    cmd = ["openssl", "enc", "-aes-256-ctr", "-K", key.hex(), "-iv", iv.hex(),
           "-in", src, "-out", dst] + (["-d"] if decrypt else [])
    subprocess.run(cmd, check=True)

def hmac_file(mk, header, path):
    h = hmac.new(mk, header, hashlib.sha256)
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.digest()

def encrypt(key_path, src, dst):
    key = load_key(key_path)
    iv = os.urandom(16)
    header = (json.dumps({"v": 1, "alg": "AES-256-CTR+HMAC-SHA256",
                           "iv": iv.hex(), "name": os.path.basename(src)}) + "\n").encode()
    with tempfile.NamedTemporaryFile(delete=False) as t:
        tmp = t.name
    try:
        openssl_ctr(key, iv, src, tmp)
        tag = hmac_file(mac_key(key), header, tmp)
        with open(dst, "wb") as out:
            out.write(header)
            with open(tmp, "rb") as f:
                for chunk in iter(lambda: f.read(1 << 20), b""):
                    out.write(chunk)
            out.write(tag)
    finally:
        os.unlink(tmp)
    print(f"encrypted {src} -> {dst}")

def decrypt(key_path, src, dst):
    key = load_key(key_path)
    data_size = os.path.getsize(src)
    with open(src, "rb") as f:
        header = f.readline()
        meta = json.loads(header)
        body_len = data_size - len(header) - 32
        if body_len < 0: sys.exit("file too short / not .tbenc")
        body = f.read(body_len)
        tag = f.read(32)
    expect = hmac.new(mac_key(key), header + body, hashlib.sha256).digest()
    if not hmac.compare_digest(expect, tag):
        sys.exit("HMAC verification FAILED - wrong key or tampered file")
    with tempfile.NamedTemporaryFile(delete=False) as t:
        t.write(body); tmp = t.name
    try:
        openssl_ctr(key, bytes.fromhex(meta["iv"]), tmp, dst, decrypt=True)
    finally:
        os.unlink(tmp)
    print(f"decrypted {src} -> {dst} (HMAC ok)")

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "keygen":
        fd = os.open(sys.argv[2], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        os.write(fd, (os.urandom(32).hex() + "\n").encode()); os.close(fd)
        print(f"key written to {sys.argv[2]} (0600) - back it up, server never sees it")
    elif cmd == "encrypt": encrypt(sys.argv[2], sys.argv[3], sys.argv[4])
    elif cmd == "decrypt": decrypt(sys.argv[2], sys.argv[3], sys.argv[4])
    else: sys.exit(__doc__)
