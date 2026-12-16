#!/usr/bin/env python3
"""Prove R2-swap compatibility: real boto3 SigV4 against TinyBucket.
Usage: BASE=http://127.0.0.1:8420 ADMIN_KEY=... python3 scripts/s3_e2e.py
Needs boto3. Creates bucket/key via JSON API, then pure S3 operations."""
import hashlib, io, json, os, sys, urllib.request
import boto3
from botocore.config import Config

BASE = os.environ.get("BASE", "http://127.0.0.1:8420").rstrip("/")
ADMIN = os.environ.get("ADMIN_KEY", "test-admin")
fails = []
def check(name, cond, extra=""):
    print(("PASS" if cond else "FAIL"), name, extra)
    if not cond: fails.append(name)

def api(method, path, body=None):
    r = urllib.request.Request(BASE + path, method=method,
        data=json.dumps(body).encode() if body is not None else None)
    r.add_header("Authorization", f"Bearer {ADMIN}")
    r.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(r) as resp:
        return json.loads(resp.read() or b"{}")

api("POST", "/api/buckets", {"name": "ota-updates"})
k = api("POST", "/api/keys", {"bucket": "ota-updates", "permission": "readwrite"})
s3 = boto3.client("s3", endpoint_url=BASE, region_name="auto",
    aws_access_key_id=k["id"], aws_secret_access_key=k["secret"],
    config=Config(signature_version="s3v4", s3={"addressing_style": "path"}))
admin_s3 = boto3.client("s3", endpoint_url=BASE, region_name="auto",
    aws_access_key_id="admin", aws_secret_access_key=ADMIN,
    config=Config(signature_version="s3v4", s3={"addressing_style": "path"}))

check("list buckets", any(b["Name"] == "ota-updates" for b in admin_s3.list_buckets()["Buckets"]))
s3.head_bucket(Bucket="ota-updates"); check("head bucket", True)

payload = b"APK-BYTES-" * 5000
r = s3.put_object(Bucket="ota-updates", Key="mobile/dukani-pos-9.9.9.apk", Body=payload,
                  ContentType="application/vnd.android.package-archive")
check("put object", bool(r["ETag"]))
got = s3.get_object(Bucket="ota-updates", Key="mobile/dukani-pos-9.9.9.apk")["Body"].read()
check("get object", got == payload)
ranged = s3.get_object(Bucket="ota-updates", Key="mobile/dukani-pos-9.9.9.apk",
                       Range="bytes=10-19")["Body"].read()
check("range", ranged == payload[10:20])
lst = s3.list_objects_v2(Bucket="ota-updates", Prefix="mobile/")
check("list v2", lst["KeyCount"] == 1 and lst["Contents"][0]["Size"] == len(payload))
head = s3.head_object(Bucket="ota-updates", Key="mobile/dukani-pos-9.9.9.apk")
check("head object", head["ContentLength"] == len(payload))

url = s3.generate_presigned_url("get_object",
    Params={"Bucket": "ota-updates", "Key": "mobile/dukani-pos-9.9.9.apk"}, ExpiresIn=600)
with urllib.request.urlopen(url) as resp:
    check("presigned SigV4 get", resp.read() == payload)

# Multipart via boto3 transfer (forces multipart with small threshold)
big = os.urandom(6 * 1024 * 1024)
s3.upload_fileobj(io.BytesIO(big), "ota-updates", "big/backup.tar",
    Config=boto3.s3.transfer.TransferConfig(multipart_threshold=1024 * 1024,
                                            multipart_chunksize=1024 * 1024))
got_big = s3.get_object(Bucket="ota-updates", Key="big/backup.tar")["Body"].read()
check("multipart upload", hashlib.sha256(got_big).digest() == hashlib.sha256(big).digest())

# Versioning
admin_s3.put_bucket_versioning(Bucket="ota-updates",
    VersioningConfiguration={"Status": "Enabled"})
v = admin_s3.get_bucket_versioning(Bucket="ota-updates")
check("versioning enabled", v.get("Status") == "Enabled")
s3.put_object(Bucket="ota-updates", Key="config.json", Body=b'{"v":1}')
s3.put_object(Bucket="ota-updates", Key="config.json", Body=b'{"v":2}')
versions = s3.list_object_versions(Bucket="ota-updates", Prefix="config.json")
vs = [x for x in versions.get("Versions", []) if x["Key"] == "config.json"]
check("two versions kept", len(vs) == 2, f"versions={len(vs)}")
old = [x for x in vs if x["Size"] == 7]
bodies = sorted(s3.get_object(Bucket="ota-updates", Key="config.json",
                 VersionId=x["VersionId"])["Body"].read() for x in vs)
check("old version readable", bodies == [b'{"v":1}', b'{"v":2}'])
s3.delete_object(Bucket="ota-updates", Key="config.json")
try:
    s3.get_object(Bucket="ota-updates", Key="config.json")
    check("delete marker hides current", False)
except s3.exceptions.NoSuchKey:
    check("delete marker hides current", True)
versions = s3.list_object_versions(Bucket="ota-updates", Prefix="config.json")
check("history survives delete", len(versions.get("Versions", [])) == 2
      and len(versions.get("DeleteMarkers", [])) == 1)

s3.copy_object(Bucket="ota-updates", Key="mobile/latest.apk",
               CopySource={"Bucket": "ota-updates", "Key": "mobile/dukani-pos-9.9.9.apk"})
check("copy object", s3.get_object(Bucket="ota-updates", Key="mobile/latest.apk")["Body"].read() == payload)
s3.delete_objects(Bucket="ota-updates", Delete={"Objects": [{"Key": "mobile/latest.apk"}]})
lst = s3.list_objects_v2(Bucket="ota-updates", Prefix="mobile/latest")
check("multi delete", lst["KeyCount"] == 0)

print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)
