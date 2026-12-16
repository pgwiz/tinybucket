#!/usr/bin/env bash
# Phase 24: aws-cli + rclone compatibility matrix against TinyBucket.
# Usage: TB_ENDPOINT=https://bucket.pgwiz.cloud TB_KEY=tb_... TB_SECRET=... ./scripts/compat-matrix.sh
set -u
EP="${TB_ENDPOINT:-http://127.0.0.1:8420}"; B="${TB_BUCKET:-compat-test}"
export AWS_ACCESS_KEY_ID="${TB_KEY:?}" AWS_SECRET_ACCESS_KEY="${TB_SECRET:?}" AWS_DEFAULT_REGION=auto
fail=0; check(){ echo "== $1"; shift; "$@" || { echo "FAIL: $1"; fail=1; }; }
command -v aws >/dev/null && {
  check "aws mb" aws --endpoint-url "$EP" s3 mb "s3://$B" || true
  echo hello-tinybucket > /tmp/tb-compat.txt
  check "aws cp up" aws --endpoint-url "$EP" s3 cp /tmp/tb-compat.txt "s3://$B/hello.txt"
  check "aws ls" aws --endpoint-url "$EP" s3 ls "s3://$B/"
  check "aws cp down" aws --endpoint-url "$EP" s3 cp "s3://$B/hello.txt" /tmp/tb-compat-down.txt
  check "aws presign" aws --endpoint-url "$EP" s3 presign "s3://$B/hello.txt"
} || echo "aws-cli not installed, skipped"
command -v rclone >/dev/null && {
  export RCLONE_CONFIG_TB_TYPE=s3 RCLONE_CONFIG_TB_PROVIDER=Other RCLONE_CONFIG_TB_ENDPOINT="$EP" RCLONE_CONFIG_TB_ACCESS_KEY_ID="$TB_KEY" RCLONE_CONFIG_TB_SECRET_ACCESS_KEY="$TB_SECRET" RCLONE_CONFIG_TB_REGION=auto
  check "rclone lsd" rclone lsd "tb:$B"
  check "rclone copy" rclone copy /tmp/tb-compat.txt "tb:$B/rclone/"
  check "rclone ls" rclone ls "tb:$B"
} || echo "rclone not installed, skipped"
exit $fail
