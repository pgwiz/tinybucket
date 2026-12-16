# MEGA tier research spike (phase 46) — verdict: DO NOT BUILD (yet)

Date: 2026-12-16. Question: can MEGA be a TinyBucket external tier?

## Findings
- MEGA has **no official public API** for third-party storage integration.
  The documented surface is their own web/mobile/desktop clients and the
  MEGAcmd / MEGAsync tools; the underlying protocol (encrypted, RSA/AES
  key-wrapped nodes) is reverse-engineered by unofficial libraries
  (e.g. mega.py, megajs), which break when MEGA changes endpoints and
  have a history of account-flagging when used for automation.
- Terms of Service restrict automated/abusive use and non-official
  clients; storing backups via an unofficial client risks account
  termination — unacceptable for a backup tier whose whole point is
  durability. A terminated account = lost blobs.
- End-to-end encryption is native to MEGA, which fits the encrypted-blob
  model, but key management is account-bound, not per-blob, and export/
  recovery depends on their client.
- Free tier quotas and transfer limits make it unsuitable as a reliable
  cold tier compared with Drive/Dropbox (real APIs, OAuth, documented
  quotas) and Telegram (documented Bot API, chunking).

## Verdict
No MEGA code. Revisit only if MEGA ships an official API/SDK with
documented third-party terms. Until then: hot = local TinyBucket,
warm = Drive/Dropbox, cold = Telegram (encrypted chunks), photos =
Google Photos sink. `placement: "mega"` is reserved in the API so the
config shape is ready if the verdict ever changes.
