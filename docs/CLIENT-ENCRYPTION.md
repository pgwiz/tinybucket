# Client-side encryption (phase 31)
Encrypt before upload; TinyBucket stores only `.tbenc` ciphertext and never
sees the key. AES-256-CTR + HMAC-SHA256 (encrypt-then-MAC, tamper-evident).
```bash
scripts/tb-crypt.py keygen ~/backup.key        # 0600, back this up offline
scripts/tb-crypt.py encrypt ~/backup.key db.tar db.tar.tbenc
# upload db.tar.tbenc to any bucket / external tier
scripts/tb-crypt.py decrypt ~/backup.key db.tar.tbenc db.tar
```
Losing the key = losing the backup. Store a copy in a password manager.
