import json,urllib.request,urllib.error,hashlib
B="http://127.0.0.1:18420"; A={"Authorization":"Bearer test-admin"}
def call(m,p,data=None,h=None,raw=False):
    body=data if isinstance(data,(bytes,type(None))) else json.dumps(data).encode()
    r=urllib.request.Request(B+p,data=body,method=m,headers={**A,**(h or {})})
    if isinstance(data,dict): r.add_header("Content-Type","application/json")
    try:
        with urllib.request.urlopen(r) as x:
            b=x.read(); return x.status,(b if raw else json.loads(b or b"{}"))
    except urllib.error.HTTPError as e:
        b=e.read(); return e.code,(b if raw else json.loads(b or b"{}"))
fails=[]
def check(n,c,x=""):
    print("PASS" if c else "FAIL",n,x)
    if not c: fails.append(n)
call("POST","/api/buckets",{"name":"feat"})
# compression
call("PUT","/api/buckets/feat/compression",{"enabled":True})
payload=(b"hello tinybucket "*5000)
s,r=call("PUT","/api/buckets/feat/objects/big.txt",payload)
check("compression put",s==201,r)
s,data=call("GET","/api/buckets/feat/objects/big.txt",raw=True)
check("compression roundtrip",data==payload)
s,data=call("GET","/api/buckets/feat/objects/big.txt",h={"Range":"bytes=10-19"},raw=True)
check("compression range",data==payload[10:20],data)
s,r=call("GET","/api/buckets/feat/objects")
o=r["objects"][0]; check("stored smaller",o["stored_size"]<o["size"],f"{o['stored_size']}<{o['size']} enc={o['encoding']}")
# dedup same content second key (same bucket compression)
call("PUT","/api/buckets/feat/objects/big2.txt",payload)
s,r=call("GET","/api/dedup"); check("dedup saved",r["saved_bytes"]>=len(payload),r)
# snapshot
s,snap=call("POST","/api/buckets/feat/snapshots",{"name":"test"})
check("snapshot",s==201 and len(snap["objects"])>=2,snap.get("id"))
s,r=call("GET","/api/buckets/feat/snapshots"); check("snapshot list",len(r["snapshots"])>=1)
# object lock
call("PUT","/api/buckets/feat/object-lock",{"lock_days":1})
call("PUT","/api/buckets/feat/objects/locked.txt",b"worm")
s,r=call("DELETE","/api/buckets/feat/objects/locked.txt")
check("lock blocks delete",s==403,r)
call("PUT","/api/buckets/feat/object-lock",{"lock_days":0})
# legal hold
call("POST","/api/buckets/feat/legal-hold",{"key":"big.txt","hold":True})
s,r=call("DELETE","/api/buckets/feat/objects/big.txt"); check("legal hold blocks",s==403)
call("POST","/api/buckets/feat/legal-hold",{"key":"big.txt","hold":False})
# quota
s,k=call("POST","/api/keys",{"bucket":"feat","permission":"readwrite","quota_bytes":10})
tok={"Authorization":f"Bearer {k['id']}.{k['secret']}"}
r=urllib.request.Request(B+"/api/buckets/feat/objects/toobig",data=b"x"*100,method="PUT",headers=tok)
try:
    urllib.request.urlopen(r); check("quota blocks",False)
except urllib.error.HTTPError as e: check("quota blocks",e.code==413,e.code)
s,r=call("GET","/api/usage"); check("usage keys",any(x["quota_bytes"]==10 for x in r["keys"]),r["keys"][-1:])
# audit
s,r=call("GET","/api/audit?tail=5"); check("audit entries",len(r["entries"])>0,r["entries"][-1])
# scrub
s,r=call("POST","/api/admin/scrub",{"bucket":"feat"}); check("scrub clean",r["corrupt"]==[] and r["ok"]==r["checked"],r)
# placement/tiering/tiers health
call("PUT","/api/buckets/feat/placement",{"placement":"drive"})
call("PUT","/api/buckets/feat/tiering",{"policy":"warm:0:drive"})
s,r=call("GET","/api/buckets/feat/tiering"); check("tiering candidates",len(r["candidates"])>0,len(r["candidates"]))
s,r=call("GET","/api/tiers/health"); check("tiers health",len(r["tiers"])==6)
# webhook config
s,r=call("PUT","/api/buckets/feat/webhook",{"url":"http://127.0.0.1:9/hook"}); check("webhook config",r["webhook_url"].endswith("/hook"))
print("FAILURES:",fails or "none")
