//! TinyBucket — custom minimal R2/S3-like backup storage.
//! Single precompiled Rust binary, filesystem storage, streaming I/O.
//! Features: buckets, scoped access keys, presigned URLs, Range GET,
//! multipart upload, CORS for the TypeScript dashboard.
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

type HmacSha256 = Hmac<Sha256>;
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
struct Config {
    addr: String,
    data_dir: PathBuf,
    admin_key: String,
    signing_secret: Vec<u8>,
    public_host: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct AccessKey {
    id: String,
    secret_hash: String,
    /// Raw secret kept in keys.json (0600) because SigV4 verification needs it,
    /// same model as MinIO/Garage access keys. Protect DATA_DIR.
    #[serde(default)]
    secret: String,
    bucket: String,
    permission: String, // read | write | readwrite
    created: u64,
    #[serde(default)] quota_bytes: u64,
    #[serde(default)] requests: u64,
    /// Flagged = shown/shared/exposed. Only flagged keys may be rotated.
    #[serde(default)] flagged: bool,
    #[serde(default = "default_generation")] generation: u64,
    #[serde(default)] rotated: u64,
    /// Human label for admin-generated scoped keys (e.g. who it was given to).
    #[serde(default)] label: String,
    /// Object-key prefix this key is confined to ("" = whole bucket).
    #[serde(default)] prefix: String,
    /// Unix expiry; 0 = never expires.
    #[serde(default)] expires: u64,
    /// Revoked keys stay on record but authenticate nowhere.
    #[serde(default)] revoked: bool,
}
impl AccessKey {
    fn perm(&self) -> Perm {
        match self.permission.as_str() {
            "read" => Perm::Read,
            "write" => Perm::Write,
            _ => Perm::ReadWrite,
        }
    }
    fn is_active_at(&self, t: u64) -> bool {
        !self.revoked && (self.expires == 0 || self.expires > t)
    }
    fn is_active(&self) -> bool { self.is_active_at(now()) }
    /// Prefix confinement: unscoped keys reach every key in their bucket;
    /// a prefix-scoped key only reaches keys under its prefix.
    fn allows_object(&self, key: &str) -> bool {
        self.prefix.is_empty() || key.starts_with(&self.prefix)
    }
}
fn valid_key_prefix(prefix: &str) -> bool {
    !prefix.starts_with('/') && !prefix.contains("..")
}
/// Prefix gate for an optional scoped credential. None means admin (or a
/// public/presigned grant checked separately by the caller), so it passes;
/// callers always combine this with a Perm check.
fn key_prefix_allows(key: &Option<AccessKey>, object_key: &str) -> bool {
    key.as_ref().map(|k| k.allows_object(object_key)).unwrap_or(true)
}
fn filter_key_prefix<T>(items: Vec<T>, key: &Option<AccessKey>, get: impl Fn(&T) -> &str) -> Vec<T> {
    match key {
        Some(k) if !k.prefix.is_empty() =>
            items.into_iter().filter(|i| k.allows_object(get(i))).collect(),
        _ => items,
    }
}
fn default_generation() -> u64 { 1 }

/// Admin key state persisted in DATA_DIR/admin-key.json (0600).
/// `key` empty means the env ADMIN_KEY is in use; rotation writes an
/// override here so the env file never needs editing. Only a flagged
/// admin key (e.g. one shown in chat) may be rotated.
#[derive(Serialize, Deserialize, Clone)]
struct AdminKeyState {
    #[serde(default)] key: String,
    #[serde(default)] flagged: bool,
    #[serde(default = "default_generation")] generation: u64,
    #[serde(default)] rotated: u64,
}
impl Default for AdminKeyState {
    fn default() -> Self { Self { key: String::new(), flagged: false, generation: 1, rotated: 0 } }
}

#[derive(Serialize, Deserialize, Clone)]
struct ObjectMeta {
    key: String,
    size: u64,
    etag: String,
    content_type: String,
    modified: u64,
    #[serde(default = "default_version")]
    version_id: String,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    delete_marker: bool,
    #[serde(default)]
    cache_control: String,
    #[serde(default)]
    metadata: HashMap<String, String>,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)] deduped: bool,
    #[serde(default)] encoding: String,
    #[serde(default)] stored_size: u64,
    #[serde(default)] retain_until: u64,
    #[serde(default)] legal_hold: bool,
    #[serde(default)] tier: String,
}
fn default_version() -> String { "null".to_string() }

#[derive(Serialize, Deserialize, Clone, Default)]
struct BucketConfig {
    #[serde(default)] versioning: bool,
    #[serde(default)] public_read: bool,
    #[serde(default)] lifecycle_expire_days: u64,
    #[serde(default)] abort_multipart_days: u64,
    #[serde(default)] public_prefixes: Vec<String>,
    #[serde(default)] compression: bool,
    #[serde(default)] lock_days: u64,
    #[serde(default)] webhook_url: String,
    #[serde(default)] placement: String,
    #[serde(default)] tier_policy: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct MultipartMeta {
    bucket: String,
    key: String,
    content_type: String,
    created: u64,
}

/// Phase 41: storage backend abstraction. Local FS is the primary backend;
/// external tiers (Drive/Dropbox/Telegram, phases 42-45) are blob stores
/// behind scripts, with TinyBucket keeping the index (meta.tier).
trait StorageBackend {
    fn name(&self) -> &'static str;
    fn bucket_dir(&self, bucket: &str) -> PathBuf;
}
struct LocalFs { data_dir: PathBuf }
impl StorageBackend for LocalFs {
    fn name(&self) -> &'static str { "local" }
    fn bucket_dir(&self, bucket: &str) -> PathBuf { self.data_dir.join("buckets").join(bucket) }
}
const KNOWN_TIERS: &[&str] = &["local", "drive", "dropbox", "photos", "telegram", "mega"];

struct State {
    cfg: Config,
    keys: Mutex<Vec<AccessKey>>,
    admin: Mutex<AdminKeyState>,
    started: u64,
    /// Failed /library/access attempts per client IP (unix secs), for
    /// brute-force rate limiting. In-memory: a restart clears lockouts.
    access_failures: Mutex<HashMap<String, Vec<u64>>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}
fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}
fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    } else {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((t >> (i % 16 * 8)) & 0xff) as u8 ^ (i as u8).wrapping_mul(37);
        }
    }
    hex(&buf)
}
fn valid_bucket(name: &str) -> bool {
    (3..=63).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-') && !name.ends_with('-')
}
fn rss_kb() -> u64 {
    fs::read_to_string("/proc/self/status").ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).map(|l| l.to_string()))
        .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        .unwrap_or(0)
}


// ---------- Automated setup: one-time documentation PDF ----------
// POST /api/admin/setup-link {domain, dashboard?} writes a setup PDF tailored
// to the linked domain into DATA_DIR/setup/<sha256(token)>.pdf and returns a
// one-time /setup/<token> link. GET that link serves the PDF exactly once,
// then deletes it (24h expiry). The token itself is never stored or logged.
fn pdf_escape(t: &str) -> String {
    t.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)")
        .chars().filter(|c| (*c as u32) < 128).collect()
}
fn make_pdf(lines: &[String]) -> Vec<u8> {
    // Minimal dependency-free text PDF, Helvetica, paginated.
    let mut wrapped: Vec<String> = Vec::new();
    for l in lines {
        if l.len() <= 96 { wrapped.push(l.clone()); continue; }
        let mut rest = l.as_str();
        while rest.len() > 96 {
            let cut = rest[..96].rfind(' ').unwrap_or(96);
            wrapped.push(rest[..cut].to_string());
            rest = rest[cut..].trim_start();
        }
        wrapped.push(rest.to_string());
    }
    let pages: Vec<&[String]> = wrapped.chunks(46).collect();
    let pages = if pages.is_empty() { vec![&[][..]] } else { pages };
    // Objects: 1 catalog, 2 pages, 3 font, then per page: page obj + content obj
    let mut objs: Vec<Vec<u8>> = Vec::new();
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).into_bytes());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    for (i, page) in pages.iter().enumerate() {
        let content_id = 5 + i * 2;
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] \
            /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", content_id).into_bytes());
        let mut stream = String::from("BT /F1 10 Tf 48 794 Td 14 TL\n");
        for line in page.iter() {
            stream.push_str(&format!("({}) Tj T*\n", pdf_escape(line)));
        }
        stream.push_str("ET");
        objs.push(format!("<< /Length {} >>\nstream\n{}\nendstream", stream.len(), stream).into_bytes());
    }
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in &offsets {
        out.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        objs.len() + 1, xref).as_bytes());
    out
}
fn valid_domain(d: &str) -> bool {
    d.len() >= 4 && d.len() <= 253 && d.contains('.')
        && d.split('.').all(|l| !l.is_empty() && l.len() <= 63
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !l.starts_with('-') && !l.ends_with('-'))
}
fn setup_pdf_lines(domain: &str, dashboard: &str, admin_key: &str) -> Vec<String> {
    let ep = format!("https://{}", domain);
    vec![
        "TinyBucket - Initial Setup Documentation".into(),
        "========================================".into(),
        "".into(),
        format!("Linked domain (endpoint): {}", ep),
        format!("Health check:             {}/healthz", ep),
        format!("Virtual-host buckets:     https://<bucket>.{}/<key>", domain),
        format!("Path-style buckets:       {}/<bucket>/<key>", ep),
        if dashboard.is_empty() { "Dashboard: deploy frontend/ to Vercel, connect with endpoint + admin key below.".into() }
        else { format!("Dashboard:                {}", dashboard) },
        "".into(),
        "ADMIN KEY (keep secret - this PDF link works once, then it is deleted)".into(),
        admin_key.to_string(),
        "If this key is ever shown/shared: flag it (POST /api/admin/flag-key),".into(),
        "then rotate (POST /api/admin/rotate-key). Only flagged keys can rotate;".into(),
        "the old key dies immediately.".into(),
        "".into(),
        "S3 / R2-swap settings".into(),
        format!("  Endpoint: {}   Region: auto   Addressing: path-style (virtual-host also works)", ep),
        "  Access key: create a scoped key per bucket (dashboard Keys, or".into(),
        "  POST /api/keys {\"bucket\":\"my-bucket\",\"permission\":\"readwrite\"}).".into(),
        "  Never put the admin key in CI - scoped key into GitHub Actions secrets:".into(),
        "    printf '%s' \"$KEY_ID\" | gh secret set TINYBUCKET_ACCESS_KEY_ID --repo OWNER/REPO".into(),
        format!("    printf '%s' '{}' | gh secret set TINYBUCKET_ENDPOINT --repo OWNER/REPO", ep),
        "".into(),
        "boto3 example".into(),
        "  import boto3; from botocore.config import Config".into(),
        format!("  s3 = boto3.client('s3', endpoint_url='{}', region_name='auto',", ep),
        "      aws_access_key_id='tb_...', aws_secret_access_key='...',".into(),
        "      config=Config(signature_version='s3v4', s3={'addressing_style':'path'}))".into(),
        "".into(),
        "Domain linking".into(),
        format!("  DNS: A/AAAA {} -> this server (DNS-only, not proxied, for large uploads).", domain),
        format!("  Wildcard (virtual-host buckets): *.{} -> this server, wildcard TLS via", domain),
        "  DNS-01: certbot certonly --dns-cloudflare -d '*.DOMAIN' -d DOMAIN".into(),
        "  nginx reverse-proxies to 127.0.0.1:8420 (unlimited body, buffering off).".into(),
        "".into(),
        "Server".into(),
        "  Service: systemctl status tinybucket   Env: /etc/tinybucket/env (0600)".into(),
        "  Data: /var/lib/tinybucket (protect it - keys.json holds key secrets, 0600)".into(),
        "  Regenerate this PDF: POST /api/admin/setup-link {\"domain\":\"...\"} (admin)".into(),
        "  One-time link expires in 24h and is deleted after first download.".into(),
    ]
}

impl State {
    fn bucket_dir(&self, bucket: &str) -> PathBuf {
        self.cfg.data_dir.join("buckets").join(bucket)
    }
    fn objects_dir(&self, bucket: &str) -> PathBuf {
        self.bucket_dir(bucket).join("objects")
    }
    fn object_paths(&self, bucket: &str, key: &str, version: &str) -> (PathBuf, PathBuf) {
        let h = sha256_hex(key.as_bytes());
        let dir = self.objects_dir(bucket);
        (dir.join(format!("{}.{}.data", h, version)), dir.join(format!("{}.{}.json", h, version)))
    }
    fn bucket_config(&self, bucket: &str) -> BucketConfig {
        fs::read_to_string(self.bucket_dir(bucket).join("config.json")).ok()
            .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    fn ensure_bucket_config(&self, bucket: &str) {
        // Creation (admin template/API/S3) must write config.json: without it
        // the bucket silently defaults private and never shows in /library.
        let path = self.bucket_dir(bucket).join("config.json");
        if !path.exists() { self.save_bucket_config(bucket, &BucketConfig::default()); }
    }
    fn save_bucket_config(&self, bucket: &str, cfg: &BucketConfig) {
        let _ = fs::create_dir_all(self.bucket_dir(bucket));
        let _ = fs::write(self.bucket_dir(bucket).join("config.json"),
            serde_json::to_string(cfg).unwrap());
    }
    fn all_versions(&self, bucket: &str, prefix: &str) -> Vec<ObjectMeta> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(self.objects_dir(bucket)) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().map(|x| x == "json").unwrap_or(false) {
                    if let Ok(s) = fs::read_to_string(&p) {
                        if let Ok(m) = serde_json::from_str::<ObjectMeta>(&s) {
                            if m.key.starts_with(prefix) { out.push(m); }
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.key.cmp(&b.key).then(b.seq.cmp(&a.seq)));
        out
    }
    fn latest_meta(&self, bucket: &str, key: &str, version: Option<&str>) -> Option<ObjectMeta> {
        self.all_versions(bucket, key).into_iter()
            .filter(|m| m.key == key)
            .filter(|m| version.map(|v| v == m.version_id).unwrap_or(true))
            .max_by_key(|m| m.seq)
    }
    fn save_keys(&self) {
        let keys = self.keys.lock().unwrap();
        if let Ok(s) = serde_json::to_string_pretty(&*keys) {
            let path = self.cfg.data_dir.join("keys.json");
            let _ = fs::write(&path, s);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            }
        }
    }
    fn list_objects(&self, bucket: &str, prefix: &str) -> Vec<ObjectMeta> {
        let mut latest: HashMap<String, ObjectMeta> = HashMap::new();
        for m in self.all_versions(bucket, prefix) {
            let e = latest.entry(m.key.clone()).or_insert_with(|| m.clone());
            if m.seq > e.seq { *e = m; }
        }
        let mut out: Vec<ObjectMeta> = latest.into_values().filter(|m| !m.delete_marker).collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }
    fn admin_key(&self) -> String {
        let a = self.admin.lock().unwrap();
        if a.key.is_empty() { self.cfg.admin_key.clone() } else { a.key.clone() }
    }
    fn save_admin(&self) {
        let a = self.admin.lock().unwrap();
        if let Ok(s) = serde_json::to_string_pretty(&*a) {
            let path = self.cfg.data_dir.join("admin-key.json");
            let _ = fs::write(&path, s);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            }
        }
    }
    fn sign(&self, method: &str, bucket: &str, key: &str, expires: u64) -> String {
        let mut mac = HmacSha256::new_from_slice(&self.cfg.signing_secret).unwrap();
        mac.update(format!("{}\n{}\n{}\n{}", method, bucket, key, expires).as_bytes());
        hex(&mac.finalize().into_bytes())
    }
}

// ---------- HTTP helpers ----------
fn header(req: &Request, name: &str) -> Option<String> {
    req.headers().iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}
fn cors_headers(req: &Request) -> Vec<Header> {
    let origin = header(req, "Origin").unwrap_or_else(|| "*".into());
    vec![
        Header::from_bytes(&b"Access-Control-Allow-Origin"[..], origin.as_bytes()).unwrap(),
        Header::from_bytes(&b"Access-Control-Allow-Methods"[..], &b"GET,PUT,POST,DELETE,HEAD,OPTIONS"[..]).unwrap(),
        Header::from_bytes(&b"Access-Control-Allow-Headers"[..], &b"Authorization,Content-Type,X-Admin-Key,X-Access-Key-Id,X-Access-Key-Secret,Range"[..]).unwrap(),
        Header::from_bytes(&b"Access-Control-Expose-Headers"[..], &b"ETag,Content-Range,Accept-Ranges,Content-Length"[..]).unwrap(),
        Header::from_bytes(&b"Vary"[..], &b"Origin"[..]).unwrap(),
    ]
}
fn json(req: Request, status: u16, value: serde_json::Value) {
    let body = value.to_string();
    let mut resp = Response::from_string(body).with_status_code(StatusCode(status));
    for h in cors_headers(&req) { resp.add_header(h); }
    resp.add_header(Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap());
    let _ = req.respond(resp);
}
fn err(req: Request, status: u16, msg: &str) {
    json(req, status, serde_json::json!({"error": msg}));
}
fn read_body(req: &mut Request, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    req.as_reader().take(limit).read_to_end(&mut buf)?;
    Ok(buf)
}
fn parse_query(qs: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for pair in qs.split('&').filter(|s| !s.is_empty()) {
        let mut it = pair.splitn(2, '=');
        let k = url_decode(it.next().unwrap_or(""));
        let v = url_decode(it.next().unwrap_or(""));
        m.insert(k, v);
    }
    m
}
fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v); i += 3;
                } else { out.push(bytes[i]); i += 1; }
            }
            b'+' => { out.push(b' '); i += 1; }
            b => { out.push(b); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn url_encode(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
        _ => format!("%{:02X}", b),
    }).collect()
}

// ---------- Auth ----------
#[derive(PartialEq, Clone, Copy, Debug)]
enum Perm { None, Read, Write, ReadWrite, Admin }
impl Perm {
    fn can_read(&self) -> bool { matches!(self, Perm::Read | Perm::ReadWrite | Perm::Admin) }
    fn can_write(&self) -> bool { matches!(self, Perm::Write | Perm::ReadWrite | Perm::Admin) }
}
fn auth(state: &State, req: &Request, bucket: Option<&str>) -> Perm {
    auth_with_key(state, req, bucket).0
}
/// Like auth(), but also returns the verified scoped key (None for admin)
/// so callers can enforce its object-key prefix. Expired/revoked keys
/// authenticate as Perm::None everywhere.
fn auth_with_key(state: &State, req: &Request, bucket: Option<&str>) -> (Perm, Option<AccessKey>) {
    let bearer = header(req, "Authorization")
        .and_then(|v| v.strip_prefix("Bearer ").map(|s| s.trim().to_string()));
    let admin_key = state.admin_key();
    if let Some(tok) = &bearer {
        if !admin_key.is_empty() && tok == &admin_key { return (Perm::Admin, None); }
    }
    if let Some(k) = header(req, "X-Admin-Key") {
        if !admin_key.is_empty() && k == admin_key { return (Perm::Admin, None); }
    }
    let (id, secret) = match (header(req, "X-Access-Key-Id"), header(req, "X-Access-Key-Secret")) {
        (Some(i), Some(s)) => (Some(i), Some(s)),
        _ => match bearer.as_deref().and_then(|t| t.split_once('.')) {
            Some((i, s)) => (Some(i.to_string()), Some(s.to_string())),
            None => (None, None),
        },
    };
    if let (Some(id), Some(secret)) = (id, secret) {
        let keys = state.keys.lock().unwrap();
        if let Some(k) = keys.iter().find(|k| k.id == id) {
            if k.is_active() && k.secret_hash == sha256_hex(secret.trim().as_bytes()) {
                if bucket.map(|b| b == k.bucket).unwrap_or(true) {
                    return (k.perm(), Some(k.clone()));
                }
            }
        }
    }
    // Secret alone as Bearer (no "id." prefix): the secret is 24 random
    // bytes, so a hash lookup is as safe as id+secret. This matches what
    // the dashboard/docs show users ("Secret: ...") — previously a
    // secret-only Bearer silently fell through to Perm::None / 403.
    if let Some(tok) = &bearer {
        if !tok.contains('.') {
            let hash = sha256_hex(tok.as_bytes());
            let keys = state.keys.lock().unwrap();
            if let Some(k) = keys.iter().find(|k| k.secret_hash == hash) {
                if k.is_active() && bucket.map(|b| b == k.bucket).unwrap_or(true) {
                    return (k.perm(), Some(k.clone()));
                }
            }
        }
    }
    (Perm::None, None)
}
// Bucket a non-admin credential is scoped to, for narrowing list endpoints.
// Callers must authenticate first (auth()/sigv4_auth()); this only identifies
// which single bucket an already-verified scoped key belongs to, so a scoped
// key never enumerates other buckets' names, object counts or sizes.
// Returns None for admin/unknown credentials — list callers fail closed.
fn scoped_bucket_name(state: &State, req: &Request, query: Option<&HashMap<String, String>>) -> Option<String> {
    let bearer = header(req, "Authorization")
        .and_then(|v| v.strip_prefix("Bearer ").map(|s| s.trim().to_string()));
    let keys = state.keys.lock().unwrap();
    if let (Some(id), Some(secret)) = (header(req, "X-Access-Key-Id"), header(req, "X-Access-Key-Secret")) {
        if let Some(k) = keys.iter().find(|k| k.id == id) {
            if k.is_active() && k.secret_hash == sha256_hex(secret.trim().as_bytes()) { return Some(k.bucket.clone()); }
        }
    }
    if let Some(tok) = &bearer {
        if let Some((id, secret)) = tok.split_once('.') {
            if let Some(k) = keys.iter().find(|k| k.id == id) {
                if k.is_active() && k.secret_hash == sha256_hex(secret.trim().as_bytes()) { return Some(k.bucket.clone()); }
            }
        } else {
            let hash = sha256_hex(tok.as_bytes());
            if let Some(k) = keys.iter().find(|k| k.secret_hash == hash) {
                if k.is_active() { return Some(k.bucket.clone()); }
            }
        }
    }
    // SigV4: signature already verified by sigv4_auth() before this is used
    // on the S3 list path; here we only map credential id -> its bucket.
    let credential = query.and_then(|q| q.get("X-Amz-Credential").cloned())
        .or_else(|| header(req, "Authorization")
        .and_then(|v| v.split("Credential=").nth(1).map(|s| s.split(',').next().unwrap_or("").trim().to_string()))
        .filter(|s| !s.is_empty()));
    if let Some(cred) = credential {
        if let Some(id) = cred.split('/').next() {
            if let Some(k) = keys.iter().find(|k| k.id == id) {
                if k.is_active() { return Some(k.bucket.clone()); }
            }
        }
    }
    None
}
fn presigned_ok(state: &State, method: &str, bucket: &str, key: &str, q: &HashMap<String, String>) -> bool {
    let (Some(exp), Some(sig)) = (q.get("expires"), q.get("sig")) else { return false };
    let Ok(exp) = exp.parse::<u64>() else { return false };
    if exp < now() { return false; }
    state.sign(method, bucket, key, exp) == *sig
}

// ---------- Library private access cookie ----------
// POST /library/access with a read/readwrite scoped key sets
// tb_access = <key_id>.<exp>.<hmac> where hmac is HMAC-SHA256 with the
// signing secret over "library:<id>:<exp>". The cookie alone grants
// nothing: every request re-checks the key still exists, is unexpired /
// unrevoked, can read, and covers the bucket + object prefix.
const LIBRARY_COOKIE: &str = "tb_access";
fn library_cookie_exp(key_expires: u64, t: u64) -> u64 {
    let session = t + 12 * 3600;
    if key_expires > 0 { session.min(key_expires) } else { session }
}
fn library_cookie_value(secret: &[u8], key_id: &str, exp: u64) -> String {
    let mut mac = HmacSha256::new_from_slice(secret).unwrap();
    mac.update(format!("library:{}:{}", key_id, exp).as_bytes());
    format!("{}.{}.{}", key_id, exp, hex(&mac.finalize().into_bytes()))
}
fn verify_library_cookie(secret: &[u8], value: &str, t: u64) -> Option<(String, u64)> {
    let mut parts = value.splitn(3, '.');
    let id = parts.next()?;
    let exp: u64 = parts.next()?.parse().ok()?;
    let sig = parts.next()?;
    if id.is_empty() || exp <= t { return None; }
    let expected = library_cookie_value(secret, id, exp);
    let expected_sig = expected.rsplit('.').next()?;
    if sig.len() != expected_sig.len() { return None; }
    let mut diff = 0u8;
    for (a, b) in sig.bytes().zip(expected_sig.bytes()) { diff |= a ^ b; }
    if diff != 0 { return None; }
    Some((id.to_string(), exp))
}
fn cookie_value(req: &Request, name: &str) -> Option<String> {
    let raw = header(req, "Cookie")?;
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k == name { return Some(v.to_string()); }
        }
    }
    None
}
/// The read-capable scoped key behind a valid tb_access cookie, if any.
/// Write-only, expired and revoked keys never resolve here.
fn library_access_key(state: &State, req: &Request) -> Option<AccessKey> {
    let value = cookie_value(req, LIBRARY_COOKIE)?;
    let (id, exp) = verify_library_cookie(&state.cfg.signing_secret, &value, now())?;
    let keys = state.keys.lock().unwrap();
    let k = keys.iter().find(|k| k.id == id)?;
    if !k.is_active() || !k.perm().can_read() { return None; }
    if k.expires > 0 && exp > k.expires { return None; }
    Some(k.clone())
}
fn library_cookie_allows(state: &State, req: &Request, bucket: &str, object_key: &str) -> bool {
    library_access_key(state, req)
        .map(|k| k.bucket == bucket && k.allows_object(object_key))
        .unwrap_or(false)
}
// ---------- Library access rate limit (brute-force guard) ----------
// 5 failed key entries per client IP in 15 minutes locks further attempts
// (even correct ones) until the oldest failure leaves the window; a
// success clears the IP. A global cap blunts distributed guessing.
const ACCESS_MAX_FAILURES: usize = 5;
const ACCESS_GLOBAL_MAX_FAILURES: usize = 100;
const ACCESS_WINDOW_SECS: u64 = 15 * 60;
/// Seconds until another attempt is allowed, or None if allowed now.
fn access_retry_after(failures: &[u64], t: u64, max: usize, window: u64) -> Option<u64> {
    let in_window: Vec<u64> = failures.iter().cloned()
        .filter(|f| *f > t.saturating_sub(window) && *f <= t).collect();
    if in_window.len() < max { return None; }
    let oldest = *in_window.iter().min().unwrap();
    Some((oldest + window).saturating_sub(t).max(1))
}
/// Cloudflare edge ranges (cloudflare.com/ips, fetched 2026-12-25).
/// bucket.pgwiz.cloud is proxied, so nginx sees a rotating edge IP;
/// the real client is in CF-Connecting-IP, trusted only when the
/// nginx peer (X-Real-IP) is actually a Cloudflare edge address, so
/// direct-to-origin requests cannot spoof it to dodge the limit.
const CLOUDFLARE_CIDRS: &[&str] = &[
    "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22",
    "103.31.4.0/22", "141.101.64.0/18", "108.162.192.0/18",
    "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22",
    "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13",
    "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
    "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32",
    "2405:b500::/32", "2405:8100::/32", "2a06:98c0::/29",
    "2c0f:f248::/32",
];
fn ip_in_cidr(ip: std::net::IpAddr, cidr: &str) -> bool {
    let Some((net, bits)) = cidr.split_once('/') else { return false };
    let (Ok(net), Ok(bits)) = (net.parse::<std::net::IpAddr>(), bits.parse::<u32>()) else {
        return false;
    };
    let (a, b, total) = match (ip, net) {
        (std::net::IpAddr::V4(a), std::net::IpAddr::V4(b)) =>
            (u32::from(a) as u128, u32::from(b) as u128, 32),
        (std::net::IpAddr::V6(a), std::net::IpAddr::V6(b)) =>
            (u128::from(a), u128::from(b), 128),
        _ => return false,
    };
    if bits > total { return false; }
    if bits == 0 { return true; }
    let shift = total - bits;
    (a >> shift) == (b >> shift)
}
fn is_cloudflare_ip(ip: std::net::IpAddr) -> bool {
    CLOUDFLARE_CIDRS.iter().any(|c| ip_in_cidr(ip, c))
}
/// Client identity for rate limiting. Behind our nginx (loopback peer)
/// X-Real-IP is set by nginx and cannot be spoofed through it; when
/// that peer is a Cloudflare edge, CF-Connecting-IP is the client.
/// Direct peers use their socket address; headers they send are ignored.
fn access_client_ip(remote: Option<std::net::IpAddr>, x_real_ip: Option<&str>,
                    cf_connecting_ip: Option<&str>) -> String {
    if let Some(ip) = remote {
        if ip.is_loopback() {
            if let Some(x) = x_real_ip {
                if let Ok(peer) = x.trim().parse::<std::net::IpAddr>() {
                    if is_cloudflare_ip(peer) {
                        if let Some(cf) = cf_connecting_ip {
                            if let Ok(client) = cf.trim().parse::<std::net::IpAddr>() {
                                return client.to_string();
                            }
                        }
                    }
                    return peer.to_string();
                }
            }
        }
        return ip.to_string();
    }
    "unknown".to_string()
}
fn access_rate_limited(state: &State, client: &str, t: u64) -> Option<u64> {
    let map = state.access_failures.lock().unwrap();
    let per_ip = map.get(client)
        .and_then(|f| access_retry_after(f, t, ACCESS_MAX_FAILURES, ACCESS_WINDOW_SECS));
    let global = map.get("*")
        .and_then(|f| access_retry_after(f, t, ACCESS_GLOBAL_MAX_FAILURES, ACCESS_WINDOW_SECS));
    per_ip.into_iter().chain(global).max()
}
fn access_record_failure(state: &State, client: &str, t: u64) {
    let mut map = state.access_failures.lock().unwrap();
    // Bound memory under IP-spray: drop entries fully outside the window.
    if map.len() > 10_000 {
        map.retain(|_, f| f.iter().any(|x| *x > t.saturating_sub(ACCESS_WINDOW_SECS)));
    }
    for key in [client.to_string(), "*".to_string()] {
        let f = map.entry(key).or_default();
        f.retain(|x| *x > t.saturating_sub(ACCESS_WINDOW_SECS));
        f.push(t);
    }
}
fn access_clear_failures(state: &State, client: &str) {
    state.access_failures.lock().unwrap().remove(client);
}
fn redirect_resp(req: Request, location: &str, set_cookie: Option<String>) {
    let mut resp = Response::empty(StatusCode(303));
    resp.add_header(Header::from_bytes(&b"Location"[..], location.as_bytes()).unwrap());
    resp.add_header(Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap());
    if let Some(c) = set_cookie {
        resp.add_header(Header::from_bytes(&b"Set-Cookie"[..], c.as_bytes()).unwrap());
    }
    let _ = req.respond(resp);
}

// ---------- Object IO ----------
fn store_stream<R: Read>(state: &State, bucket: &str, key: &str, content_type: &str, reader: &mut R) -> io::Result<ObjectMeta> {
    store_stream_cc(state, bucket, key, content_type, "", reader)
}
fn store_stream_cc<R: Read>(state: &State, bucket: &str, key: &str, content_type: &str, cache_control: &str, reader: &mut R) -> io::Result<ObjectMeta> {
    store_stream_full(state, bucket, key, content_type, cache_control, HashMap::new(), reader)
}
fn store_stream_full<R: Read>(state: &State, bucket: &str, key: &str, content_type: &str, cache_control: &str, metadata: HashMap<String, String>, reader: &mut R) -> io::Result<ObjectMeta> {
    let bcfg = state.bucket_config(bucket);
    let versioning = bcfg.versioning;
    let encoding = if bcfg.compression { "gzip".to_string() } else { String::new() };
    let version_id = if versioning { random_hex(12) } else { "null".to_string() };
    let (data_path, meta_path) = state.object_paths(bucket, key, &version_id);
    fs::create_dir_all(state.objects_dir(bucket))?;
    let tmp = data_path.with_extension(format!("tmp{}", random_hex(4)));
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    {
        let raw = File::create(&tmp)?;
        let mut sink: Box<dyn Write> = if encoding == "gzip" {
            Box::new(flate2::write::GzEncoder::new(raw, flate2::Compression::default()))
        } else { Box::new(raw) };
        let mut buf = [0u8; 65536];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 { break; }
            hasher.update(&buf[..n]);
            sink.write_all(&buf[..n])?;
            size += n as u64;
        }
        sink.flush()?;
        drop(sink);
        File::open(&tmp)?.sync_all()?;
    }
    let stored_size = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(size);
    let etag = hex(&hasher.finalize());
    // Phase 33: dedup by content hash across buckets via hardlink.
    let mut deduped = false;
    if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
        for e in rd.flatten() {
            let bname = e.file_name().to_string_lossy().into_owned();
            for m in state.all_versions(&bname, "") {
                if m.etag == etag && !m.delete_marker && m.encoding == encoding {
                    let (existing, _) = state.object_paths(&bname, &m.key, &m.version_id);
                    if existing != data_path && existing.exists() {
                        let _ = fs::remove_file(&data_path);
                        if fs::hard_link(&existing, &data_path).is_ok() { deduped = true; }
                        break;
                    }
                }
            }
            if deduped { break; }
        }
    }
    if deduped { let _ = fs::remove_file(&tmp); } else { fs::rename(&tmp, &data_path)?; }
    let seq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    let meta = ObjectMeta {
        key: key.to_string(), size, etag,
        content_type: content_type.to_string(), modified: now(),
        version_id, seq, delete_marker: false, cache_control: cache_control.to_string(), metadata, tags: HashMap::new(),
        deduped, encoding, stored_size, retain_until: if bcfg.lock_days > 0 { now() + bcfg.lock_days * 86400 } else { 0 }, legal_hold: false, tier: String::new(),
    };
    fs::write(&meta_path, serde_json::to_string(&meta).unwrap())?;
    notify_webhook(state, "object.created", bucket, key, &meta.etag, meta.size);
    Ok(meta)
}

fn notify_webhook(state: &State, event: &str, bucket: &str, key: &str, etag: &str, size: u64) {
    let url = state.bucket_config(bucket).webhook_url;
    if url.is_empty() { return; }
    let body = serde_json::json!({"event": event, "bucket": bucket, "key": key,
        "etag": etag, "size": size, "ts": now()}).to_string();
    let mut mac = HmacSha256::new_from_slice(&state.cfg.signing_secret).unwrap();
    mac.update(body.as_bytes());
    let sig = hex(&mac.finalize().into_bytes());
    std::thread::spawn(move || {
        let _ = std::process::Command::new("curl")
            .args(["-sS", "-m", "10", "-X", "POST", "-H", "Content-Type: application/json",
                   "-H", &format!("X-TinyBucket-Signature: sha256={}", sig),
                   "--data-binary", &body, &url])
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    });
}
fn is_locked(meta: &ObjectMeta) -> bool { meta.legal_hold || meta.retain_until > now() }
fn object_reader(state: &State, bucket: &str, meta: &ObjectMeta) -> io::Result<Box<dyn Read + Send>> {
    let (data_path, _) = state.object_paths(bucket, &meta.key, &meta.version_id);
    let file = File::open(&data_path)?;
    if meta.encoding == "gzip" {
        Ok(Box::new(flate2::read::GzDecoder::new(file)))
    } else {
        Ok(Box::new(file))
    }
}
fn parse_range(h: &str, size: u64) -> Option<(u64, u64)> {
    let spec = h.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    if a.is_empty() {
        let suffix: u64 = b.parse().ok()?;
        if suffix == 0 || size == 0 { return None; }
        Some((size.saturating_sub(suffix), size - 1))
    } else {
        let start: u64 = a.parse().ok()?;
        if start >= size { return None; }
        let end: u64 = if b.is_empty() { size - 1 } else { b.parse::<u64>().ok()?.min(size - 1) };
        if end < start { return None; }
        Some((start, end))
    }
}


// ---------- S3-compatible API (SigV4, path-style) ----------
// Lets aws-cli / boto3 / R2 publish scripts swap endpoint to TinyBucket.
fn url_encode_query(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{:02X}", b),
    }).collect()
}
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&apos;")
}
fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
        .replace("&apos;", "'").replace("&amp;", "&")
}
fn iso8601(epoch: u64) -> String {
    // civil-from-days algorithm
    let days = (epoch / 86400) as i64;
    let secs = epoch % 86400;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe/1460 + doe/36524 - doe/146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365*yoe + yoe/4 - yoe/100);
    let mp = (5*doy + 2)/153;
    let d = doy - (153*mp+2)/5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z", y, m, d, secs/3600, (secs%3600)/60, secs%60)
}
fn xml_resp(req: Request, status: u16, body: String) {
    let mut resp = Response::from_string(body).with_status_code(StatusCode(status));
    for h in cors_headers(&req) { resp.add_header(h); }
    resp.add_header(Header::from_bytes(&b"Content-Type"[..], &b"application/xml"[..]).unwrap());
    let _ = req.respond(resp);
}
fn s3_error(req: Request, status: u16, code: &str, msg: &str) {
    xml_resp(req, status, format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{}</Code><Message>{}</Message></Error>",
        code, xml_escape(msg)));
}
fn hmac_bytes(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).unwrap();
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}
/// Verify SigV4 (header or presigned query). Returns Perm for the bucket.
#[allow(dead_code)]
fn sigv4_auth(state: &State, req: &Request, method_str: &str, path_raw: &str,
              query: &HashMap<String, String>, bucket: Option<&str>) -> Perm {
    sigv4_auth_with_key(state, req, method_str, path_raw, query, bucket).0
}
/// SigV4 verify that also returns the scoped key for prefix enforcement.
/// Expired/revoked keys fail verification (Perm::None) even with a valid
/// signature, including SigV4-presigned URLs.
fn sigv4_auth_with_key(state: &State, req: &Request, method_str: &str, path_raw: &str,
              query: &HashMap<String, String>, bucket: Option<&str>) -> (Perm, Option<AccessKey>) {
    let (credential, signed_headers, signature, amz_date, payload_hash);
    if let Some(authz) = header(req, "Authorization") {
        if !authz.starts_with("AWS4-HMAC-SHA256") { return (Perm::None, None); }
        let mut cred = ""; let mut sh = ""; let mut sig = "";
        for part in authz["AWS4-HMAC-SHA256".len()..].split(',') {
            let part = part.trim();
            if let Some(v) = part.strip_prefix("Credential=") { cred = v; }
            if let Some(v) = part.strip_prefix("SignedHeaders=") { sh = v; }
            if let Some(v) = part.strip_prefix("Signature=") { sig = v; }
        }
        credential = cred.to_string(); signed_headers = sh.to_string(); signature = sig.to_string();
        amz_date = header(req, "x-amz-date").unwrap_or_default();
        payload_hash = header(req, "x-amz-content-sha256").unwrap_or_else(|| "UNSIGNED-PAYLOAD".into());
    } else if query.get("X-Amz-Algorithm").map(|v| v.as_str()) == Some("AWS4-HMAC-SHA256") {
        credential = query.get("X-Amz-Credential").cloned().unwrap_or_default();
        signed_headers = query.get("X-Amz-SignedHeaders").cloned().unwrap_or_default();
        signature = query.get("X-Amz-Signature").cloned().unwrap_or_default();
        amz_date = query.get("X-Amz-Date").cloned().unwrap_or_default();
        payload_hash = "UNSIGNED-PAYLOAD".to_string();
        // expiry check
        if let (Some(exp), Ok(secs)) = (query.get("X-Amz-Expires"), query.get("X-Amz-Expires").map(|v| v.parse::<u64>()).unwrap_or(Ok(0))) {
            let _ = exp;
            // amz_date YYYYMMDDTHHMMSSZ -> rough epoch via days; reuse check: signed date + expires > now
            if let Some(signed_epoch) = parse_amz_date(&amz_date) {
                if signed_epoch + secs < now() { return (Perm::None, None); }
            }
        }
    } else {
        return (Perm::None, None);
    }
    let cred_parts: Vec<&str> = credential.split('/').collect();
    if cred_parts.len() != 5 { return (Perm::None, None); }
    let (access_id, date, region) = (cred_parts[0], cred_parts[1], cred_parts[2]);
    let (secret, perm, access_key) = if access_id == "admin" {
        (state.admin_key(), Perm::Admin, None)
    } else {
        let keys = state.keys.lock().unwrap();
        match keys.iter().find(|k| k.id == access_id) {
            Some(k) if !k.secret.is_empty() && k.is_active() => {
                if bucket.map(|b| b != k.bucket).unwrap_or(false) { return (Perm::None, None); }
                (k.secret.clone(), k.perm(), Some(k.clone()))
            }
            _ => return (Perm::None, None),
        }
    };
    if secret.is_empty() { return (Perm::None, None); }
    // Canonical request
    let canonical_uri = if path_raw.is_empty() { "/".to_string() } else { path_raw.to_string() };
    let mut qpairs: Vec<(String, String)> = query.iter()
        .filter(|(k, _)| *k != "X-Amz-Signature")
        .map(|(k, v)| (url_encode_query(k), url_encode_query(v))).collect();
    qpairs.sort();
    let canonical_qs = qpairs.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("&");
    let mut canonical_headers = String::new();
    for name in signed_headers.split(';') {
        let value = if name == "host" {
            header(req, "Host").unwrap_or_default()
        } else {
            header(req, name).unwrap_or_default()
        };
        canonical_headers.push_str(&format!("{}:{}\n", name, value.trim()));
    }
    let canonical_request = format!("{}\n{}\n{}\n{}\n{}\n{}",
        method_str, canonical_uri, canonical_qs, canonical_headers, signed_headers, payload_hash);
    let scope = format!("{}/{}/s3/aws4_request", date, region);
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{}\n{}\n{}",
        amz_date, scope, sha256_hex(canonical_request.as_bytes()));
    let k_date = hmac_bytes(format!("AWS4{}", secret).as_bytes(), date.as_bytes());
    let k_region = hmac_bytes(&k_date, region.as_bytes());
    let k_service = hmac_bytes(&k_region, b"s3");
    let k_signing = hmac_bytes(&k_service, b"aws4_request");
    let expected = hex(&hmac_bytes(&k_signing, string_to_sign.as_bytes()));
    if expected == signature { (perm, access_key) } else { (Perm::None, None) }
}
fn parse_amz_date(s: &str) -> Option<u64> {
    // YYYYMMDDTHHMMSSZ
    if s.len() < 15 { return None; }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[4..6].parse().ok()?;
    let d: i64 = s[6..8].parse().ok()?;
    let hh: u64 = s[9..11].parse().ok()?;
    let mm: u64 = s[11..13].parse().ok()?;
    let ss: u64 = s[13..15].parse().ok()?;
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days as u64) * 86400 + hh * 3600 + mm * 60 + ss)
}

fn public_allowed(state: &State, bucket: &str, key: &str) -> bool {
    let cfg = state.bucket_config(bucket);
    cfg.public_read || cfg.public_prefixes.iter().any(|p| key.starts_with(p.as_str()))
}
fn request_key_id(req: &Request, query: &HashMap<String, String>) -> Option<String> {
    if let Some(id) = header(req, "X-Access-Key-Id") { return Some(id); }
    if let Some(c) = query.get("X-Amz-Credential") { return c.split('/').next().map(|x| x.to_string()); }
    if let Some(a) = header(req, "Authorization") {
        if let Some(c) = a.split("Credential=").nth(1) { return c.split('/').next().map(|x| x.to_string()); }
        if let Some(t) = a.strip_prefix("Bearer ") {
            if let Some((id, _)) = t.split_once('.') { return Some(id.to_string()); }
        }
    }
    None
}
fn quota_exceeded(state: &State, bucket: &str, req: &Request, query: &HashMap<String, String>, incoming: u64) -> bool {
    let Some(id) = request_key_id(req, query) else { return false };
    let quota = { let keys = state.keys.lock().unwrap();
        keys.iter().find(|k| k.id == id && k.bucket == bucket).map(|k| k.quota_bytes).unwrap_or(0) };
    if quota == 0 { return false; }
    let used: u64 = state.list_objects(bucket, "").iter().map(|o| o.size).sum();
    used.saturating_add(incoming) > quota
}
// ---------- Public visual library ----------
// Browser-facing shelf for public buckets/prefixes only. S3 clients keep
// XML/downloads; browsers get folders, versions and platforms visually:
//   GET /library                 public bucket index
//   GET /library/<bucket>/<dir>  browse one public bucket
//   GET /dukani[/<dir>]          alias for the dukani-pos-ota bucket
//   GET /<bucket>/<dir>/         same, when Accept: text/html
//   GET /api/library[/<bucket>]  public JSON (folders/files/versions)
fn fmt_bytes(n: u64) -> String {
    if n < 1024 { format!("{} B", n) }
    else if n < 1_048_576 { format!("{:.1} KB", n as f64 / 1024.0) }
    else if n < 1_073_741_824 { format!("{:.1} MB", n as f64 / 1_048_576.0) }
    else { format!("{:.2} GB", n as f64 / 1_073_741_824.0) }
}
fn encode_path(path: &str) -> String {
    path.split('/').map(|s| url_encode(s)).collect::<Vec<_>>().join("/")
}
fn detect_version(key: &str) -> Option<String> {
    let b = key.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            let mut parts = 0;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                if b[i] == b'.' { parts += 1; }
                i += 1;
            }
            let cand = key[start..i].trim_end_matches('.');
            if parts >= 2 && cand.split('.').count() >= 3
                && cand.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
                return Some(cand.to_string());
            }
        } else { i += 1; }
    }
    None
}
fn version_key(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}
fn platform_for(key: &str) -> &'static str {
    let k = key.to_ascii_lowercase();
    if k.starts_with("mobile/") || k.contains("/mobile/") || k.ends_with(".apk") || k.ends_with(".aab") {
        "Android"
    } else if k.contains("macos") || k.contains("darwin") || k.ends_with(".dmg") || k.ends_with(".pkg") {
        "macOS"
    } else if k.contains("linux") || k.ends_with(".deb") || k.ends_with(".rpm")
        || k.ends_with(".appimage") || k.ends_with(".snap") || k.ends_with(".flatpak") {
        "Linux"
    } else if k.starts_with("desktop/") || k.ends_with(".exe") || k.ends_with(".msi") {
        "Windows"
    } else if k.contains("backend") || k.contains("server") {
        "Backend"
    } else { "Files" }
}
fn platform_order(p: &str) -> usize {
    match p { "Android" => 0, "Windows" => 1, "Linux" => 2, "macOS" => 3, "Backend" => 4, _ => 5 }
}
fn visible_objects(state: &State, bucket: &str, prefix: &str) -> Vec<ObjectMeta> {
    state.list_objects(bucket, prefix).into_iter()
        .filter(|o| public_allowed(state, bucket, &o.key)).collect()
}
fn bucket_is_public(state: &State, bucket: &str) -> bool {
    let cfg = state.bucket_config(bucket);
    cfg.public_read || !cfg.public_prefixes.is_empty()
}
fn public_bucket_names(state: &State) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                let name = e.file_name().to_string_lossy().into_owned();
                if valid_bucket(&name) && bucket_is_public(state, &name)
                    && !visible_objects(state, &name, "").is_empty() {
                    names.push(name);
                }
            }
        }
    }
    names.sort();
    names
}
fn pretty_bucket(bucket: &str) -> String {
    if bucket == "dukani-pos-ota" { return "Dukani POS".to_string(); }
    bucket.split('-').map(|w| {
        let mut c = w.chars();
        match c.next() { Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(), None => String::new() }
    }).collect::<Vec<_>>().join(" ")
}
fn public_bucket_url(state: &State, bucket: &str) -> String {
    format!("https://{}.{}/", bucket, state.cfg.public_host)
}
fn platform_icon(p: &str) -> &'static str {
    // Small inline SVG marks (no external assets, CSP img-src data: only).
    match p {
        "Android" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><rect x=\"6\" y=\"8\" width=\"12\" height=\"9\" rx=\"2\"/><path d=\"M8 8l-2-3M16 8l2-3M9 21v-4M15 21v-4\"/><circle cx=\"9.5\" cy=\"12\" r=\"1\"/><circle cx=\"14.5\" cy=\"12\" r=\"1\"/></svg>",
        "Windows" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M4 5l7-1v7H4zM13 4l7-1v8h-7zM4 13h7v7l-7-1zM13 13h7v8l-7-1z\"/></svg>",
        "Linux" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"12\" cy=\"8\" r=\"4\"/><path d=\"M7 21c0-5 2-8 5-8s5 3 5 8zM9.5 8h.01M14.5 8h.01\"/></svg>",
        "macOS" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M12 7c1-2 3-3 5-3 0 2-1 4-3 5M7 8c-3 1-4 6-2 10 1 2 3 3 5 2 1 0 3 0 4 0 2 1 4 0 5-2 1-2 1-4 0-6-2-3-6-4-9-3z\"/></svg>",
        "Folder" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z\"/></svg>",
        "Backend" => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><rect x=\"4\" y=\"4\" width=\"16\" height=\"6\" rx=\"1\"/><rect x=\"4\" y=\"14\" width=\"16\" height=\"6\" rx=\"1\"/><circle cx=\"8\" cy=\"7\" r=\"1\"/><circle cx=\"8\" cy=\"17\" r=\"1\"/></svg>",
        _ => "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M7 3h7l4 4v14H7zM14 3v5h5\"/></svg>",
    }
}
fn file_kind(key: &str) -> &'static str {
    let k = key.to_ascii_lowercase();
    if k.ends_with(".apk") || k.ends_with(".aab") { "Android app" }
    else if k.ends_with(".exe") || k.ends_with(".msi") { "Windows installer" }
    else if k.ends_with(".deb") { "Linux package (.deb)" }
    else if k.ends_with(".rpm") { "Linux package (.rpm)" }
    else if k.ends_with(".appimage") { "Linux AppImage" }
    else if k.ends_with(".dmg") { "macOS disk image" }
    else if k.ends_with(".zip") { "ZIP archive" }
    else if k.ends_with("version.json") { "Update manifest" }
    else if k.ends_with(".json") { "JSON file" }
    else { "File" }
}
fn html_resp_cache(req: Request, status: u16, body: String, cache_control: &str) {
    let head = req.method() == &Method::Head;
    let len = body.len();
    let mut resp = Response::from_string(if head { String::new() } else { body })
        .with_status_code(StatusCode(status));
    for h in cors_headers(&req) { resp.add_header(h); }
    for (k, v) in [
        ("Content-Type", "text/html; charset=utf-8"),
        ("Cache-Control", cache_control),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Content-Security-Policy",
         "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
    ] {
        resp.add_header(Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
    }
    if cache_control != "public, max-age=60" {
        resp.add_header(Header::from_bytes(&b"Vary"[..], &b"Cookie"[..]).unwrap());
    }
    resp.add_header(Header::from_bytes(&b"Content-Length"[..], len.to_string().as_bytes()).unwrap());
    let _ = req.respond(resp);
}
const LIBRARY_CSS: &str = r#"
:root{--ink:#0d0d0d;--surface:#171717;--elev:#1f1f1f;--border:#2e2a2a;--text:#f5f5f4;--muted:#b8b2ae;--faint:#8a8480;--red:#c62032;--bright:#e03144;--radius:14px}
*{box-sizing:border-box}html{scroll-behavior:smooth}body{margin:0;background:radial-gradient(900px 420px at 85% -120px,rgba(198,32,50,.20),transparent 60%),var(--ink);color:var(--text);font-family:ui-sans-system,system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;-webkit-font-smoothing:antialiased}
a{color:inherit;text-decoration:none}:focus-visible{outline:2px solid var(--bright);outline-offset:2px}
.topbar{position:sticky;top:0;z-index:20;background:rgba(13,13,13,.88);backdrop-filter:blur(10px);border-bottom:1px solid var(--border)}
.topbar .wrap{display:flex;align-items:center;gap:12px;padding:10px 24px;max-width:1180px;margin:0 auto}
.logo{display:flex;align-items:center;gap:10px;font-weight:800;letter-spacing:-.01em;white-space:nowrap}
.mark{flex:none;width:38px;height:38px;display:block}
.topnav{margin-left:auto;display:flex;gap:6px;flex-wrap:nowrap;white-space:nowrap}.topnav a{padding:8px 12px;border-radius:999px;color:var(--muted);font-size:14px;font-weight:600}.topnav a:hover{color:var(--text);background:var(--elev)}
header{padding:30px 24px 6px}.wrap{max-width:1180px;margin:0 auto}
.eyebrow{display:inline-flex;align-items:center;gap:8px;font-size:12px;font-weight:800;letter-spacing:.12em;text-transform:uppercase;color:var(--bright);border:1px solid rgba(224,49,68,.45);background:rgba(198,32,50,.10);padding:6px 10px;border-radius:999px}
h1{margin:14px 0 0;font-size:clamp(30px,5vw,46px);letter-spacing:-.03em;line-height:1.05}.sub{color:var(--muted);margin:10px 0 0;line-height:1.55;max-width:720px}
.stats{display:flex;gap:8px;flex-wrap:wrap;margin-top:18px}.stat{display:flex;align-items:baseline;gap:8px;background:var(--surface);border:1px solid var(--border);border-radius:999px;padding:8px 14px}.stat b{font-size:16px}.stat span{color:var(--faint);font-size:11px;text-transform:uppercase;letter-spacing:.07em}
main{max-width:1180px;margin:0 auto;padding:14px 24px 42px}.crumbs{display:flex;gap:8px;flex-wrap:wrap;align-items:center;color:var(--faint);margin:8px 0 4px;font-size:14px}.crumbs a{color:var(--text);font-weight:600;border-bottom:2px solid var(--red)}
.canonical{display:flex;gap:10px;align-items:center;flex-wrap:wrap;margin:14px 0 0;background:var(--surface);border:1px solid var(--border);border-left:4px solid var(--red);border-radius:var(--radius);padding:12px 14px}
.canonical .lbl{font-size:11px;font-weight:800;letter-spacing:.09em;text-transform:uppercase;color:var(--faint)}
.canonical a{font-weight:700;overflow-wrap:anywhere}.canonical a:hover{color:var(--bright)}
.toolbar{position:sticky;top:59px;z-index:15;display:flex;gap:8px;align-items:center;margin:16px 0 6px;padding:10px;background:rgba(23,23,23,.92);backdrop-filter:blur(10px);border:1px solid var(--border);border-radius:var(--radius)}
.toolbar input{flex:1 1 220px;min-width:0;min-height:44px;background:var(--ink);border:1px solid var(--border);border-radius:10px;color:var(--text);padding:10px 13px;font-size:15px}
.chips{display:flex;gap:6px;overflow-x:auto;scrollbar-width:none;padding:2px}.chips::-webkit-scrollbar{display:none}
.chip{flex:none;min-height:44px;border:1px solid var(--border);border-radius:999px;background:var(--elev);color:var(--muted);padding:9px 15px;cursor:pointer;font-weight:650;font-size:14px}.chip:hover{color:var(--text)}.chip.on{background:var(--red);border-color:var(--red);color:#fff}
.sec-head{display:flex;align-items:baseline;gap:12px;flex-wrap:wrap;margin:30px 0 12px}h2{font-size:21px;margin:0;letter-spacing:-.01em}.sec-head .hint{color:var(--faint);font-size:13px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(262px,1fr));gap:12px}
.card{background:linear-gradient(180deg,var(--elev),var(--surface));border:1px solid var(--border);border-radius:var(--radius);padding:16px;display:flex;flex-direction:column;gap:9px;transition:border-color .15s,transform .15s}
.card:hover{border-color:#4a4343;transform:translateY(-2px)}
.card .top{display:flex;justify-content:space-between;gap:10px;align-items:center}
.picon{flex:none;width:44px;height:44px;border-radius:12px;display:grid;place-items:center;background:rgba(198,32,50,.13);color:var(--bright)}
.picon svg{width:24px;height:24px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round}
.badge{font-size:11px;font-weight:800;letter-spacing:.06em;color:#fff;background:var(--red);padding:5px 8px;border-radius:999px;white-space:nowrap}.badge.grey{background:#3a3636;color:#d6d0cc}
.name{font-weight:700;overflow-wrap:anywhere;line-height:1.35}.meta{color:var(--muted);font-size:13px;line-height:1.5;overflow-wrap:anywhere}
.facts{display:flex;gap:6px;flex-wrap:wrap}.fact{font-size:12px;color:var(--muted);background:rgba(255,255,255,.04);border:1px solid var(--border);border-radius:999px;padding:4px 9px}
.actions{margin-top:auto;padding-top:4px;display:flex;gap:8px;flex-wrap:wrap}
.btn{display:inline-flex;align-items:center;gap:7px;min-height:42px;padding:9px 14px;border:1px solid var(--border);border-radius:10px;background:var(--elev);color:var(--text);font-weight:650;font-size:14px;cursor:pointer}
.btn.primary{background:var(--red);border-color:var(--red);color:#fff}.btn.primary:hover{background:var(--bright)}.btn:hover{border-color:var(--muted)}
.version{border-left:4px solid var(--red);padding-left:12px}.empty{border:1px dashed var(--border);border-radius:var(--radius);padding:24px;color:var(--muted);background:var(--surface)}
.tablewrap{overflow-x:auto;border:1px solid var(--border);border-radius:var(--radius);background:var(--surface)}
table{width:100%;border-collapse:collapse;min-width:640px}th,td{text-align:left;padding:11px 12px;border-bottom:1px solid var(--border);vertical-align:top}th{color:var(--faint);font-size:12px;text-transform:uppercase;letter-spacing:.06em}td .meta{font-size:12px}tbody tr:hover{background:rgba(255,255,255,.025)}
footer{max-width:1180px;margin:0 auto;padding:0 24px 34px;color:var(--faint);font-size:13px;line-height:1.6}.hidden{display:none!important}
.access-wrap{max-width:540px}.access-form{display:grid;gap:14px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius);padding:20px}
.access-form label{display:grid;gap:7px;font-weight:650;font-size:14px}.access-form .hint{color:var(--faint);font-weight:500;font-size:13px;line-height:1.45}
.access-form input{min-height:46px;background:var(--ink);border:1px solid var(--border);border-radius:10px;color:var(--text);padding:11px 13px;font-size:15px;width:100%}
.form-error{border:1px solid rgba(224,49,68,.55);background:rgba(198,32,50,.12);border-radius:10px;padding:11px 13px;color:#ffd7dc;font-size:14px;line-height:1.45}
@media(max-width:640px){.topbar .wrap{padding:9px 14px}header{padding:22px 14px 2px}main{padding:10px 14px 34px}footer{padding:0 14px 28px}
.toolbar{top:57px;flex-direction:column;align-items:stretch}.toolbar input{flex:none;height:44px}.canonical a{font-size:14px}.chips{margin:0 -2px}.grid{grid-template-columns:1fr}.topnav a{padding:7px 9px;font-size:13px}}
@media(prefers-reduced-motion:reduce){*{transition:none!important;scroll-behavior:auto!important}}
"#;
const LIBRARY_JS: &str = r#"
const q=document.getElementById('q');let platform='All';
function apply(){const needle=(q.value||'').toLowerCase();document.querySelectorAll('[data-search]').forEach(el=>{
 const okText=el.dataset.search.toLowerCase().includes(needle);
 const okPlatform=platform==='All'||el.dataset.platform===platform||el.dataset.platform==='All';
 el.classList.toggle('hidden',!(okText&&okPlatform));});
 document.querySelectorAll('[data-section]').forEach(sec=>{
  const any=[...sec.querySelectorAll('[data-search]')].some(el=>!el.classList.contains('hidden'));
  sec.classList.toggle('hidden',!any);});}
if(q){q.addEventListener('input',apply);}
document.querySelectorAll('[data-filter]').forEach(btn=>btn.addEventListener('click',()=>{
 platform=btn.dataset.filter;document.querySelectorAll('[data-filter]').forEach(b=>b.classList.toggle('on',b===btn));apply();}));
document.querySelectorAll('[data-copy]').forEach(btn=>btn.addEventListener('click',async()=>{
 try{await navigator.clipboard.writeText(new URL(btn.dataset.copy,location.href).href);btn.textContent='Copied';}
 catch(e){btn.textContent='Copy failed';}setTimeout(()=>btn.textContent='Copy link',1600);}));
"#;
const LIBRARY_LOGO_SVG: &str = r###"<svg class="mark" role="img" aria-label="TinyBucket" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">
<path d="M150 300a362 228 0 0 1 724 0" fill="none" stroke="#A50E16" stroke-width="46"/>
<path d="M150 300a362 228 0 0 1 724 0" fill="none" stroke="#E31E24" stroke-width="32"/>
<path d="M132 300h760l-80 428a96 96 0 0 1-96 96H308a96 96 0 0 1-96-96z" fill="#E31E24"/>
<path d="M640 300h252l-80 428a96 96 0 0 1-96 96h-44z" fill="#A50E16"/>
<ellipse cx="512" cy="300" rx="400" ry="48" fill="#fff" stroke="#E31E24" stroke-width="18"/>
<ellipse cx="512" cy="300" rx="316" ry="28" fill="#FF5C5C"/>
<path d="M512 470c44 76 75 124 75 175a75 75 0 1 1-150 0c0-51 31-99 75-175z" fill="#fff"/>
<g transform="rotate(-13 268 198)"><path d="M208 112h104l44 44v140H208z" fill="#E9F3FF" stroke="#1D6FEB" stroke-width="7"/><path d="M312 112v44h44" fill="#fff" stroke="#1D6FEB" stroke-width="6"/><path d="M232 190h96M232 224h96M232 258h64" stroke="#0B2A5B" stroke-width="8" stroke-linecap="round"/></g>
<g><path d="M426 60h128l44 44v180H426z" fill="#fff" stroke="#0B2A5B" stroke-width="7"/><path d="M554 60v44h44" fill="#E9F3FF" stroke="#0B2A5B" stroke-width="6"/><path d="M452 150h120M452 196h120M452 242h120M492 128v136M532 128v136" stroke="#00AEEF" stroke-width="6"/></g>
<g transform="rotate(13 756 198)"><path d="M696 112h104l44 44v140H696z" fill="#E9F3FF" stroke="#1D6FEB" stroke-width="7"/><path d="M800 112v44h44" fill="#fff" stroke="#1D6FEB" stroke-width="6"/><rect x="724" y="176" width="92" height="78" rx="12" fill="none" stroke="#1D6FEB" stroke-width="7"/><path d="M758 196v38l34-19z" fill="#0B2A5B"/></g>
</svg>"###;
fn library_page(title: &str, subtitle: &str, stats: &[(String, String)], body: &str) -> String {
    library_page_mode(title, subtitle, stats, body, "public")
}
fn library_page_mode(title: &str, subtitle: &str, stats: &[(String, String)], body: &str, mode: &str) -> String {
    let mut stats_html = String::new();
    for (v, l) in stats {
        stats_html.push_str(&format!("<div class=\"stat\"><b>{}</b><span>{}</span></div>",
            xml_escape(v), xml_escape(l)));
    }
    let (eyebrow, footer, logout) = match mode {
        "private" => ("Private access - unlocked",
            "TinyBucket library. You are viewing with a private access key: only its bucket and prefix are shown, private objects included.",
            "<a href=\"/library/access/logout\">Log out</a>"),
        "access" => ("Private access",
            "TinyBucket library. Enter a read access key to view its bucket, private objects included. The key is checked on the server and never shown in the page.",
            ""),
        _ => ("Public downloads - no login",
            "TinyBucket public library. Only public buckets and public prefixes are shown. Downloads use the same public object URLs as the S3 API; version.json manifests stay machine-readable.",
            ""),
    };
    format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{} - TinyBucket Library</title><meta name=\"description\" content=\"{}\">\
<style>{}</style></head><body>\
<div class=\"topbar\"><div class=\"wrap\"><a class=\"logo\" href=\"/library\">{}TinyBucket Library</a>\
<nav class=\"topnav\"><a href=\"/library\">All shelves</a><a href=\"/library/access\">Private access</a>{}</nav></div></div>\
<header><div class=\"wrap\"><span class=\"eyebrow\">{}</span>\
<h1>{}</h1><p class=\"sub\">{}</p><div class=\"stats\">{}</div></div></header><main>{}</main>\
<footer>{}</footer>\
<script>{}</script></body></html>",
        xml_escape(title), xml_escape(subtitle), LIBRARY_CSS, LIBRARY_LOGO_SVG, logout, eyebrow,
        xml_escape(title), xml_escape(subtitle), stats_html, body, footer, LIBRARY_JS)
}
fn library_access_page(req: Request, status: u16, error: Option<&str>, bucket_prefill: &str) {
    library_access_page_retry(req, status, error, bucket_prefill, None)
}
fn library_access_page_retry(req: Request, status: u16, error: Option<&str>, bucket_prefill: &str, retry_after: Option<u64>) {
    let error_html = error.map(|e| format!(
        "<div class=\"form-error\" role=\"alert\">{}</div>", xml_escape(e))).unwrap_or_default();
    let body = format!("<nav class=\"crumbs\"><a href=\"/library\">Library</a><span>/</span><span>Private access</span></nav>\
<div class=\"access-wrap\"><form class=\"access-form\" method=\"post\" action=\"/library/access\">{}\
<label>Bucket <span class=\"hint\">Optional - leave blank and the key decides.</span>\
<input name=\"bucket\" type=\"text\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"{}\" placeholder=\"my-bucket\"></label>\
<label>Access key <span class=\"hint\">The full token (id.secret) or the secret alone, as given to you.</span>\
<input name=\"key\" type=\"password\" autocomplete=\"off\" required placeholder=\"Access key\"></label>\
<button class=\"btn primary\" type=\"submit\">Unlock shelf</button></form></div>",
        error_html, xml_escape(bucket_prefill));
    let page = library_page_mode("Private access",
        "Enter an access key to see the full shelf it unlocks, private files included.",
        &[], &body, "access");
    let mut resp = Response::from_string(page).with_status_code(StatusCode(status));
    resp.add_header(Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap());
    resp.add_header(Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap());
    if let Some(secs) = retry_after {
        resp.add_header(Header::from_bytes(&b"Retry-After"[..], secs.to_string().as_bytes()).unwrap());
    }
    for h in cors_headers(&req) { resp.add_header(h); }
    let _ = req.respond(resp);
}
fn library_access_post(state: &State, mut req: Request) {
    let client = access_client_ip(
        req.remote_addr().map(|a| a.ip()), header(&req, "X-Real-IP").as_deref(),
        header(&req, "CF-Connecting-IP").as_deref());
    if let Some(secs) = access_rate_limited(state, &client, now()) {
        let mins = (secs + 59) / 60;
        return library_access_page_retry(req, 429,
            Some(&format!("Too many failed attempts. Try again in {} minute{}.",
                mins, if mins == 1 { "" } else { "s" })), "", Some(secs));
    }
    let body = read_body(&mut req, 65536).unwrap_or_default();
    let form = parse_query(&String::from_utf8_lossy(&body));
    let bucket_given = form.get("bucket").map(|v| v.trim().to_string()).unwrap_or_default();
    let token = form.get("key").or_else(|| form.get("token"))
        .or_else(|| form.get("access_key")).map(|v| v.trim().to_string()).unwrap_or_default();
    let found: Option<AccessKey> = {
        let keys = state.keys.lock().unwrap();
        let candidate = if let Some((id, secret)) = token.split_once('.') {
            keys.iter().find(|k| k.id == id
                && k.secret_hash == sha256_hex(secret.trim().as_bytes()))
        } else if token.is_empty() {
            None
        } else {
            let hash = sha256_hex(token.as_bytes());
            keys.iter().find(|k| k.secret_hash == hash)
        };
        candidate.filter(|k| k.is_active() && k.perm().can_read()
            && (bucket_given.is_empty() || bucket_given == k.bucket)).cloned()
    };
    let Some(k) = found else {
        access_record_failure(state, &client, now());
        // One generic error: never reveal whether bucket/key/permission failed.
        return library_access_page(req, 401,
            Some("That access key was not accepted. Check the bucket and key, then try again."),
            &bucket_given);
    };
    access_clear_failures(state, &client);
    let exp = library_cookie_exp(k.expires, now());
    let cookie = format!("{}={}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        LIBRARY_COOKIE, library_cookie_value(&state.cfg.signing_secret, &k.id, exp),
        exp.saturating_sub(now()));
    let dir = if k.prefix.is_empty() || k.prefix.ends_with('/') {
        k.prefix.clone()
    } else { format!("{}/", k.prefix) };
    let location = format!("/library/{}/{}", encode_path(&k.bucket), encode_path(&dir));
    redirect_resp(req, &location, Some(cookie));
}
fn library_access_logout(req: Request) {
    let cookie = format!("{}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0", LIBRARY_COOKIE);
    redirect_resp(req, "/library", Some(cookie));
}
fn library_index(state: &State, req: Request) {
    let names = public_bucket_names(state);
    let access = library_access_key(state, &req);
    let mut cards = String::new();
    let mut total_objects = 0usize;
    let mut total_bytes = 0u64;
    // A valid private-access cookie always shows its bucket card, even when
    // the bucket is private or only partly public. Counts cover only the
    // key's prefix, never the rest of the bucket.
    if let Some(k) = &access {
        let objs: Vec<ObjectMeta> = state.list_objects(&k.bucket, &k.prefix)
            .into_iter().filter(|o| k.allows_object(&o.key)).collect();
        let dir = if k.prefix.is_empty() || k.prefix.ends_with('/') {
            k.prefix.clone()
        } else { format!("{}/", k.prefix) };
        let scope = if k.prefix.is_empty() { "whole bucket".to_string() }
            else { format!("prefix {}", k.prefix) };
        let label = if k.label.is_empty() { String::new() }
            else { format!(" - {}", k.label) };
        cards.push_str(&format!("<article class=\"card\" data-search=\"{} private access\" data-platform=\"All\">\
<div class=\"top\"><span class=\"badge\">PRIVATE ACCESS</span><span class=\"badge grey\">{}</span></div>\
<div class=\"name\">{}</div><div class=\"meta\">{} - {} objects - {}{}<br>Unlocked with your access key{}</div>\
<div class=\"actions\"><a class=\"btn primary\" href=\"/library/{}/{}\">Open private shelf</a>\
<a class=\"btn\" href=\"/library/access/logout\">Log out</a></div></article>",
            xml_escape(&k.bucket), xml_escape(&scope), xml_escape(&pretty_bucket(&k.bucket)),
            xml_escape(&k.bucket), objs.len(), fmt_bytes(objs.iter().map(|o| o.size).sum()),
            if k.expires > 0 { format!("<br>Key expires {}", &iso8601(k.expires)[..10]) } else { String::new() },
            xml_escape(&label), encode_path(&k.bucket), encode_path(&dir)));
    }
    // Dukani gets its short public shelf first when present.
    if names.iter().any(|n| n == "dukani-pos-ota") {
        let objs = visible_objects(state, "dukani-pos-ota", "");
        let latest = objs.iter().filter_map(|o| detect_version(&o.key))
            .max_by(|a, b| version_key(a).cmp(&version_key(b))).unwrap_or_default();
        cards.push_str(&format!("<article class=\"card\" data-search=\"dukani pos android windows linux macos\" data-platform=\"All\">\
<div class=\"top\"><span class=\"badge\">DUKANI</span><span class=\"badge grey\">v{}</span></div>\
<div class=\"name\">Dukani POS downloads</div><div class=\"meta\">Browse versions and platforms visually: Android, Windows, Linux and macOS.</div>\
<div class=\"actions\"><a class=\"btn primary\" href=\"{}\">Open public bucket</a><a class=\"btn\" href=\"/dukani\">/dukani shelf</a></div></article>",
            xml_escape(&latest), public_bucket_url(state, "dukani-pos-ota")));
    }
    for name in &names {
        let objs = visible_objects(state, name, "");
        total_objects += objs.len();
        total_bytes += objs.iter().map(|o| o.size).sum::<u64>();
        let mut platforms: Vec<&str> = objs.iter().map(|o| platform_for(&o.key)).collect();
        platforms.sort_by_key(|p| platform_order(p)); platforms.dedup();
        cards.push_str(&format!("<article class=\"card\" data-search=\"{} {}\" data-platform=\"All\">\
<div class=\"top\"><span class=\"badge grey\">PUBLIC BUCKET</span></div>\
<div class=\"name\">{}</div><div class=\"meta\">{} - {} objects - {}<br>{}</div>\
<div class=\"actions\"><a class=\"btn primary\" href=\"{}\">Open public bucket</a>\
<a class=\"btn\" href=\"/library/{}/\">Library view</a></div></article>",
            xml_escape(name), xml_escape(&platforms.join(" ")), xml_escape(&pretty_bucket(name)),
            xml_escape(name), objs.len(), fmt_bytes(objs.iter().map(|o| o.size).sum()),
            xml_escape(&platforms.join(" / ")), public_bucket_url(state, name), encode_path(name)));
    }
    if cards.is_empty() {
        cards = "<div class=\"empty\">No public buckets yet. Mark a bucket public-read, or publish a public prefix, and it will appear here. Have an access key? Use <a href=\"/library/access\"><b>Private access</b></a>.</div>".to_string();
    }
    let body = format!("<nav class=\"crumbs\"><a href=\"/library\">Library</a><span>/</span><span>{}</span></nav>\
<div class=\"toolbar\"><input id=\"q\" type=\"search\" placeholder=\"Search shelves, versions, platforms...\" aria-label=\"Search library\"></div>\
<section data-section><h2>{}</h2><div class=\"grid\">{}</div></section>",
        if access.is_some() { "Shelves" } else { "Public shelves" },
        if access.is_some() { "Shelves" } else { "Public shelves" }, cards);
    let stats = vec![
        (names.len().to_string(), "public buckets".to_string()),
        (total_objects.to_string(), "public objects".to_string()),
        (fmt_bytes(total_bytes), "stored".to_string()),
    ];
    let (mode, cache, subtitle) = if access.is_some() {
        ("private", "private, no-store",
         "Your private shelf is unlocked below, alongside the public shelves.")
    } else {
        ("public", "public, max-age=60",
         "Visually browse public buckets like a library - folders, versions, platforms and downloads.")
    };
    html_resp_cache(req, 200, library_page_mode("TinyBucket Library", subtitle, &stats, &body, mode), cache);
}
fn library_browse(state: &State, req: Request, bucket: &str, prefix: &str,
                  base_path: &str, object_base: &str, title_override: Option<&str>) {
    // A valid tb_access cookie for THIS bucket unlocks the full shelf
    // (private objects included) within the key's prefix.
    let access = library_access_key(state, &req).filter(|k| k.bucket == bucket);
    let access_view = access.is_some();
    if !valid_bucket(bucket) || !state.bucket_dir(bucket).is_dir()
        || (!bucket_is_public(state, bucket) && !access_view) {
        let body = "<div class=\"empty\">This shelf was not found. It may be private, renamed, or not published yet. Have an access key? Use <a href=\"/library/access\"><b>Private access</b></a>.</div>\
<p><a class=\"btn\" href=\"/library\">Back to library</a></p>".to_string();
        return html_resp_cache(req, 404, library_page("Shelf not found", "TinyBucket library", &[], &body), "no-store");
    }
    let prefix = if prefix.is_empty() || prefix.ends_with('/') {
        prefix.to_string()
    } else { format!("{}/", prefix) };
    let objects: Vec<ObjectMeta> = match &access {
        Some(k) => state.list_objects(bucket, &prefix).into_iter()
            .filter(|o| k.allows_object(&o.key)).collect(),
        None => visible_objects(state, bucket, &prefix),
    };
    if !prefix.is_empty() && objects.is_empty() {
        // An unlocked-but-empty folder inside the key's scope is a real
        // shelf (e.g. right after login), not a 404.
        let empty_ok = access.as_ref().map(|k| {
            if k.prefix.is_empty() { return true; }
            let dir = if k.prefix.ends_with('/') { k.prefix.clone() }
                else { format!("{}/", k.prefix) };
            prefix.starts_with(&dir) || dir.starts_with(&prefix)
        }).unwrap_or(false);
        if !empty_ok {
            let body = format!("<div class=\"empty\">Nothing {} under <b>{}</b> in {}.</div>\
<p><a class=\"btn\" href=\"{}\">Back to shelf</a></p>",
                if access_view { "in your access scope" } else { "public" },
                xml_escape(&prefix), xml_escape(bucket),
                if base_path.is_empty() { "/".to_string() } else { format!("{}/", base_path) });
            return html_resp_cache(req, 404, library_page("Folder not found", "TinyBucket library", &[], &body), "no-store");
        }
    }
    let title = title_override.map(|s| s.to_string())
        .unwrap_or_else(|| format!("{} Library", pretty_bucket(bucket)));
    let total_bytes: u64 = objects.iter().map(|o| o.size).sum();
    let mut versions: Vec<String> = objects.iter().filter_map(|o| detect_version(&o.key)).collect();
    versions.sort_by(|a, b| version_key(b).cmp(&version_key(a))); versions.dedup();
    let latest_version = versions.first().cloned().unwrap_or_default();

    // Immediate folders + files under this prefix.
    let mut folders: Vec<String> = Vec::new();
    let mut immediate: Vec<&ObjectMeta> = Vec::new();
    for o in &objects {
        let rest = &o.key[prefix.len()..];
        if let Some((folder, _)) = rest.split_once('/') {
            let f = format!("{}{}/", prefix, folder);
            if !folders.contains(&f) { folders.push(f); }
        } else { immediate.push(o); }
    }
    folders.sort();

    let folder_link = |folder: &str| -> String {
        if base_path.is_empty() { format!("/{}", encode_path(folder)) }
        else { format!("{}/{}", base_path, encode_path(folder)) }
    };
    let object_link = |key: &str| -> String {
        if object_base.is_empty() { format!("/{}", encode_path(key)) }
        else { format!("{}/{}", object_base, encode_path(key)) }
    };

    // Breadcrumbs
    let root_href = if base_path.is_empty() { "/".to_string() } else { format!("{}/", base_path) };
    let mut crumbs = format!("<nav class=\"crumbs\"><a href=\"/library\">Library</a><span>/</span><a href=\"{}\">{}</a>",
        root_href, xml_escape(&pretty_bucket(bucket)));
    let mut acc = String::new();
    for part in prefix.trim_end_matches('/').split('/').filter(|s| !s.is_empty()) {
        acc.push_str(part); acc.push('/');
        crumbs.push_str(&format!("<span>/</span><a href=\"{}\">{}</a>",
            folder_link(&acc), xml_escape(part)));
    }
    crumbs.push_str("</nav>");

    // Platform filter chips
    let mut platforms: Vec<&str> = objects.iter().map(|o| platform_for(&o.key)).collect();
    platforms.sort_by_key(|p| platform_order(p)); platforms.dedup();
    let mut chips = "<div class=\"chips\"><button class=\"chip on\" data-filter=\"All\">All platforms</button>".to_string();
    for p in &platforms {
        chips.push_str(&format!("<button class=\"chip\" data-filter=\"{}\">{}</button>", p, p));
    }
    chips.push_str("</div>");

    let card_for = |o: &ObjectMeta, badge: &str| -> String {
        let platform = platform_for(&o.key);
        let file = o.key.rsplit('/').next().unwrap_or(&o.key);
        let version = detect_version(&o.key).unwrap_or_else(|| "latest".to_string());
        let visibility = if access_view {
            format!("<span class=\"fact\">{}</span>",
                if public_allowed(state, bucket, &o.key) { "Public" } else { "Private" })
        } else { String::new() };
        format!("<article class=\"card\" data-search=\"{} {} {} {}\" data-platform=\"{}\">\
<div class=\"top\"><span class=\"picon\">{}</span><span class=\"badge grey\">{}</span></div>\
<div class=\"name\">{}</div><div class=\"meta\">{}</div>\
<div class=\"facts\"><span class=\"fact\">{}</span><span class=\"fact\">{}</span><span class=\"fact\">{}</span><span class=\"fact\">Updated {}</span>{}</div>\
<div class=\"actions\"><a class=\"btn primary\" href=\"{}\" download>Download</a>\
<button class=\"btn\" data-copy=\"{}\">Copy link</button></div></article>",
            xml_escape(&o.key), platform, xml_escape(&version), xml_escape(file), platform,
            platform_icon(platform), xml_escape(badge), xml_escape(file), xml_escape(&o.key),
            platform, file_kind(&o.key), fmt_bytes(o.size),
            &iso8601(o.modified)[..10], visibility,
            object_link(&o.key), object_link(&o.key))
    };

    let mut body = String::new();
    body.push_str(&crumbs);
    if let Some(k) = &access {
        let scope = if k.prefix.is_empty() { "whole bucket".to_string() }
            else { format!("prefix {}", k.prefix) };
        body.push_str(&format!("<div class=\"canonical\"><span class=\"lbl\">Private access</span>\
<span>{} - {}{}</span><a class=\"btn\" href=\"/library/access/logout\">Log out</a></div>",
            xml_escape(bucket), xml_escape(&scope),
            if k.expires > 0 { format!(" - key expires {}", &iso8601(k.expires)[..10]) } else { String::new() }));
    } else {
        body.push_str(&format!("<div class=\"canonical\"><span class=\"lbl\">Public bucket</span>\
<a href=\"{0}\">{0}</a><button class=\"btn\" data-copy=\"{0}\">Copy link</button></div>",
            public_bucket_url(state, bucket)));
    }
    body.push_str(&format!("<div class=\"toolbar\"><input id=\"q\" type=\"search\" placeholder=\"Search versions, platforms, files...\" aria-label=\"Search this shelf\">{}</div>", chips));

    // Latest release shelf first.
    if !latest_version.is_empty() {
        let mut latest: Vec<&ObjectMeta> = objects.iter()
            .filter(|o| detect_version(&o.key).as_deref() == Some(latest_version.as_str()))
            .filter(|o| !o.key.ends_with("version.json"))
            .collect();
        latest.sort_by_key(|o| (platform_order(platform_for(&o.key)), o.key.clone()));
        if !latest.is_empty() {
            body.push_str(&format!("<section data-section><div class=\"sec-head\"><h2>Latest release - v{}</h2><span class=\"hint\">Newest build for every platform</span></div><div class=\"grid\">",
                xml_escape(&latest_version)));
            for o in latest { body.push_str(&card_for(o, &format!("v{}", latest_version))); }
            body.push_str("</div></section>");
        }
    }

    // Folders
    if !folders.is_empty() {
        body.push_str("<section data-section><div class=\"sec-head\"><h2>Folders</h2><span class=\"hint\">Browse the bucket structure</span></div><div class=\"grid\">");
        for folder in &folders {
            let name = folder.trim_end_matches('/').rsplit('/').next().unwrap_or(folder);
            let inside: Vec<&ObjectMeta> = objects.iter().filter(|o| o.key.starts_with(folder.as_str())).collect();
            let bytes: u64 = inside.iter().map(|o| o.size).sum();
            let platform = platform_for(folder);
            body.push_str(&format!("<article class=\"card folder\" data-search=\"{} {} folder\" data-platform=\"{}\">\
<div class=\"top\"><span class=\"mark\">{}</span><span class=\"badge grey\">FOLDER</span></div>\
<div class=\"name\">{}</div><div class=\"meta\">{}</div><div class=\"meta\">{} objects - {}</div>\
<div class=\"actions\"><a class=\"btn primary\" href=\"{}\">Open folder</a></div></article>",
                xml_escape(folder), platform, platform, platform_icon("Folder"),
                xml_escape(name), xml_escape(folder), inside.len(), fmt_bytes(bytes),
                folder_link(folder)));
        }
        body.push_str("</div></section>");
    }

    // Every version, newest first, grouped by platform inside the version.
    for version in versions.iter().filter(|v| *v != &latest_version) {
        let mut items: Vec<&ObjectMeta> = objects.iter()
            .filter(|o| detect_version(&o.key).as_deref() == Some(version.as_str()))
            .filter(|o| !o.key.ends_with("version.json"))
            .collect();
        if items.is_empty() { continue; }
        items.sort_by_key(|o| (platform_order(platform_for(&o.key)), o.key.clone()));
        body.push_str(&format!("<section data-section><div class=\"sec-head\"><h2 class=\"version\">Version {}</h2><span class=\"hint\">Older release, kept for rollback</span></div><div class=\"grid\">",
            xml_escape(version)));
        for o in items { body.push_str(&card_for(o, &format!("v{}", version))); }
        body.push_str("</div></section>");
    }

    // All files under this prefix (manifests, latest pointers, everything).
    body.push_str("<section data-section><div class=\"sec-head\"><h2>All files</h2><span class=\"hint\">Manifests and latest pointers included</span></div>");
    if objects.is_empty() {
        body.push_str(if access_view { "<div class=\"empty\">Nothing here yet in your access scope.</div>" } else { "<div class=\"empty\">This public shelf is empty.</div>" });
    } else {
        body.push_str("<div class=\"tablewrap\"><table><thead><tr><th>File</th><th>Platform</th><th>Size</th><th>Updated</th><th></th></tr></thead><tbody>");
        let mut sorted: Vec<&ObjectMeta> = objects.iter().collect();
        sorted.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.key.cmp(&b.key)));
        for o in sorted {
            let platform = platform_for(&o.key);
            let version = detect_version(&o.key).unwrap_or_else(|| "latest".to_string());
            let visibility = if access_view {
                if public_allowed(state, bucket, &o.key) { "Public" } else { "Private" }
            } else { "" };
            body.push_str(&format!("<tr data-search=\"{} {} {}\" data-platform=\"{}\">\
<td><div class=\"name\">{}</div><div class=\"meta\">{}</div></td><td>{}<div class=\"meta\">v{}{}</div></td>\
<td>{}</td><td>{}</td><td><a class=\"btn\" href=\"{}\" download>Download</a></td></tr>",
                xml_escape(&o.key), platform, xml_escape(&version), platform,
                xml_escape(o.key.rsplit('/').next().unwrap_or(&o.key)), xml_escape(&o.key),
                platform, xml_escape(&version),
                if visibility.is_empty() { String::new() }
                else { format!(" <span class=\"badge grey\">{}</span>", visibility) },
                fmt_bytes(o.size), &iso8601(o.modified)[..10],
                object_link(&o.key)));
        }
        body.push_str("</tbody></table></div>");
    }
    body.push_str("</section>");
    let _ = immediate;

    let subtitle = if access_view {
        if prefix.is_empty() {
            format!("{} - private access unlocked: full shelf within your key's scope, private files included.", bucket)
        } else {
            format!("{} / {} - private access unlocked, private files included.", bucket, prefix)
        }
    } else if prefix.is_empty() {
        format!("{} - browse folders, versions and platforms. Public downloads, no login.", bucket)
    } else {
        format!("{} / {} - public downloads, no login.", bucket, prefix)
    };
    let stats = vec![
        (if latest_version.is_empty() { "-".to_string() } else { format!("v{}", latest_version) },
         "latest version".to_string()),
        (objects.len().to_string(), "files here".to_string()),
        (folders.len().to_string(), "folders".to_string()),
        (fmt_bytes(total_bytes), "stored here".to_string()),
    ];
    let (mode, cache) = if access_view {
        ("private", "private, no-store")
    } else { ("public", "public, max-age=60") };
    html_resp_cache(req, 200, library_page_mode(&title, &subtitle, &stats, &body, mode), cache);
}
fn library_json(state: &State, req: Request, bucket: Option<&str>, prefix: &str) {
    if let Some(bucket) = bucket {
        if !valid_bucket(bucket) || !state.bucket_dir(bucket).is_dir() || !bucket_is_public(state, bucket) {
            return err(req, 404, "public shelf not found");
        }
        let prefix = if prefix.is_empty() || prefix.ends_with('/') {
            prefix.to_string()
        } else { format!("{}/", prefix) };
        let objects = visible_objects(state, bucket, &prefix);
        let mut folders: Vec<String> = Vec::new();
        for o in &objects {
            let rest = &o.key[prefix.len()..];
            if let Some((folder, _)) = rest.split_once('/') {
                let f = format!("{}{}/", prefix, folder);
                if !folders.contains(&f) { folders.push(f); }
            }
        }
        folders.sort();
        let files: Vec<serde_json::Value> = objects.iter().map(|o| serde_json::json!({
            "key": o.key, "size": o.size, "etag": o.etag,
            "content_type": o.content_type, "modified": o.modified,
            "platform": platform_for(&o.key),
            "version": detect_version(&o.key),
            "url": format!("/{}/{}", bucket, encode_path(&o.key)),
        })).collect();
        let mut versions: Vec<String> = objects.iter().filter_map(|o| detect_version(&o.key)).collect();
        versions.sort_by(|a, b| version_key(b).cmp(&version_key(a))); versions.dedup();
        return json(req, 200, serde_json::json!({
            "bucket": bucket, "prefix": prefix, "folders": folders,
            "versions": versions, "latest_version": versions.first(),
            "library_url": format!("/library/{}/{}", bucket, encode_path(&prefix)),
            "public_url": public_bucket_url(state, bucket),
            "files": files,
        }));
    }
    let buckets: Vec<serde_json::Value> = public_bucket_names(state).iter().map(|name| {
        let objs = visible_objects(state, name, "");
        let mut versions: Vec<String> = objs.iter().filter_map(|o| detect_version(&o.key)).collect();
        versions.sort_by(|a, b| version_key(b).cmp(&version_key(a))); versions.dedup();
        serde_json::json!({
            "bucket": name, "objects": objs.len(),
            "bytes": objs.iter().map(|o| o.size).sum::<u64>(),
            "latest_version": versions.first(),
            "library_url": format!("/library/{}/", name),
            "public_url": public_bucket_url(state, name),
            "alias_url": if name == "dukani-pos-ota" { Some("/dukani") } else { None },
        })
    }).collect();
    json(req, 200, serde_json::json!({"library": "/library", "dukani": "/dukani", "buckets": buckets}));
}

fn handle_s3(state: Arc<State>, mut req: Request, seg: Vec<String>,
             query: HashMap<String, String>, path_raw: String) {
    let method = req.method().clone();
    let method_str = format!("{:?}", method).to_uppercase();
    // List buckets: GET /
    if seg.is_empty() {
        let perm = sigv4_auth(&state, &req, &method_str, &path_raw, &query, None);
        let perm = if perm == Perm::None { auth(&state, &req, None) } else { perm };
        if perm == Perm::None { return s3_error(req, 403, "AccessDenied", "auth required"); }
        let mut names = Vec::new();
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() { if e.path().is_dir() { names.push(e.file_name().to_string_lossy().into_owned()); } }
        }
        // Scoped keys list only their own bucket; admin lists all.
        if perm != Perm::Admin {
            let own = scoped_bucket_name(&state, &req, Some(&query));
            names.retain(|n| Some(n) == own.as_ref());
        }
        names.sort();
        let buckets_xml: String = names.iter().map(|n| format!(
            "<Bucket><Name>{}</Name><CreationDate>{}</CreationDate></Bucket>",
            xml_escape(n), iso8601(state.started))).collect();
        return xml_resp(req, 200, format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListAllMyBucketsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Owner><ID>tinybucket</ID></Owner><Buckets>{}</Buckets></ListAllMyBucketsResult>",
            buckets_xml));
    }
    let bucket = seg[0].clone();
    if !valid_bucket(&bucket) { return s3_error(req, 400, "InvalidBucketName", "invalid bucket"); }
    let (perm_sig, key_sig) = sigv4_auth_with_key(&state, &req, &method_str, &path_raw, &query, Some(&bucket));
    let (perm, access_key) = if perm_sig == Perm::None {
        auth_with_key(&state, &req, Some(&bucket))
    } else { (perm_sig, key_sig) };

    // Bucket-level operations
    if seg.len() == 1 {
        match method {
            Method::Put if query.contains_key("versioning") => {
                if perm != Perm::Admin { return s3_error(req, 403, "AccessDenied", "admin required"); }
                let body = String::from_utf8_lossy(&read_body(&mut req, 65536).unwrap_or_default()).into_owned();
                let mut cfg = state.bucket_config(&bucket);
                cfg.versioning = body.contains("<Status>Enabled</Status>");
                state.save_bucket_config(&bucket, &cfg);
                let mut resp = Response::empty(StatusCode(200));
                for h in cors_headers(&req) { resp.add_header(h); }
                let _ = req.respond(resp);
                return;
            }
            Method::Put => {
                if perm != Perm::Admin { return s3_error(req, 403, "AccessDenied", "admin required"); }
                let _ = fs::create_dir_all(state.objects_dir(&bucket));
                state.ensure_bucket_config(&bucket);
                let mut resp = Response::empty(StatusCode(200));
                for h in cors_headers(&req) { resp.add_header(h); }
                resp.add_header(Header::from_bytes(&b"Location"[..], format!("/{}", bucket).as_bytes()).unwrap());
                let _ = req.respond(resp);
                return;
            }
            Method::Head => {
                if perm == Perm::None { return s3_error(req, 403, "AccessDenied", "auth required"); }
                let status = if state.bucket_dir(&bucket).is_dir() { 200 } else { 404 };
                let mut resp = Response::empty(StatusCode(status));
                for h in cors_headers(&req) { resp.add_header(h); }
                let _ = req.respond(resp);
                return;
            }
            Method::Delete => {
                if perm != Perm::Admin { return s3_error(req, 403, "AccessDenied", "admin required"); }
                if !state.list_objects(&bucket, "").is_empty() {
                    return s3_error(req, 409, "BucketNotEmpty", "bucket not empty");
                }
                let _ = fs::remove_dir_all(state.bucket_dir(&bucket));
                let mut resp = Response::empty(StatusCode(204));
                for h in cors_headers(&req) { resp.add_header(h); }
                let _ = req.respond(resp);
                return;
            }
            Method::Get if query.contains_key("versioning") => {
                if !perm.can_read() { return s3_error(req, 403, "AccessDenied", "read required"); }
                let status = if state.bucket_config(&bucket).versioning { "<Status>Enabled</Status>" } else { "" };
                return xml_resp(req, 200, format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><VersioningConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">{}</VersioningConfiguration>", status));
            }
            Method::Get if query.contains_key("versions") => {
                if !perm.can_read() { return s3_error(req, 403, "AccessDenied", "read required"); }
                let prefix = query.get("prefix").cloned().unwrap_or_default();
                let mut xml = String::new();
                for v in filter_key_prefix(state.all_versions(&bucket, &prefix), &access_key, |v| &v.key) {
                    if v.delete_marker {
                        xml.push_str(&format!("<DeleteMarker><Key>{}</Key><VersionId>{}</VersionId><IsLatest>true</IsLatest><LastModified>{}</LastModified></DeleteMarker>",
                            xml_escape(&v.key), v.version_id, iso8601(v.modified)));
                    } else {
                        xml.push_str(&format!("<Version><Key>{}</Key><VersionId>{}</VersionId><IsLatest>true</IsLatest><LastModified>{}</LastModified><ETag>\"{}\"</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Version>",
                            xml_escape(&v.key), v.version_id, iso8601(v.modified), v.etag, v.size));
                    }
                }
                return xml_resp(req, 200, format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListVersionsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{}</Name><Prefix>{}</Prefix><IsTruncated>false</IsTruncated>{}</ListVersionsResult>",
                    xml_escape(&bucket), xml_escape(&prefix), xml));
            }
            Method::Post if query.contains_key("delete") => {
                if !perm.can_write() { return s3_error(req, 403, "AccessDenied", "write required"); }
                let body = String::from_utf8_lossy(&read_body(&mut req, 1_000_000).unwrap_or_default()).into_owned();
                let mut deleted = String::new();
                for chunk in body.split("<Key>").skip(1) {
                    if let Some(end) = chunk.find("</Key>") {
                        let key = xml_unescape(&chunk[..end]);
                        if !key_prefix_allows(&access_key, &key) {
                            deleted.push_str(&format!("<Error><Key>{}</Key><Code>AccessDenied</Code></Error>", xml_escape(&key)));
                            continue;
                        }
                        if let Some(m) = state.latest_meta(&bucket, &key, None) {
                            if !is_locked(&m) {
                                let (d, mp) = state.object_paths(&bucket, &key, &m.version_id);
                                let _ = fs::remove_file(d); let _ = fs::remove_file(mp);
                            }
                        }
                        deleted.push_str(&format!("<Deleted><Key>{}</Key></Deleted>", xml_escape(&key)));
                    }
                }
                return xml_resp(req, 200, format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><DeleteResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">{}</DeleteResult>", deleted));
            }
            Method::Get => {
                // ListObjects V1/V2
                if !perm.can_read() && !state.bucket_config(&bucket).public_read {
                    return s3_error(req, 403, "AccessDenied", "read required");
                }
                if !state.bucket_dir(&bucket).is_dir() {
                    return s3_error(req, 404, "NoSuchBucket", "bucket not found");
                }
                let prefix = query.get("prefix").cloned().unwrap_or_default();
                let delimiter = query.get("delimiter").cloned().unwrap_or_default();
                let max_keys: usize = query.get("max-keys").and_then(|v| v.parse().ok()).unwrap_or(1000);
                let token = query.get("continuation-token").cloned().unwrap_or_default();
                let all = filter_key_prefix(state.list_objects(&bucket, &prefix), &access_key, |o| &o.key);
                let mut contents = String::new();
                let mut prefixes: Vec<String> = Vec::new();
                let mut count = 0usize;
                let mut truncated = false;
                let mut last_key = String::new();
                for o in all.iter().filter(|o| o.key.as_str() > token.as_str()) {
                    if !delimiter.is_empty() {
                        let rest = &o.key[prefix.len()..];
                        if let Some(idx) = rest.find(&delimiter) {
                            let p = format!("{}{}", prefix, &rest[..idx + delimiter.len()]);
                            if !prefixes.contains(&p) { prefixes.push(p); }
                            continue;
                        }
                    }
                    if count >= max_keys { truncated = true; break; }
                    count += 1;
                    last_key = o.key.clone();
                    contents.push_str(&format!(
                        "<Contents><Key>{}</Key><LastModified>{}</LastModified><ETag>\"{}\"</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                        xml_escape(&o.key), iso8601(o.modified), o.etag, o.size));
                }
                let common: String = prefixes.iter().map(|p| format!(
                    "<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>", xml_escape(p))).collect();
                let next = if truncated {
                    format!("<NextContinuationToken>{}</NextContinuationToken>", xml_escape(&last_key))
                } else { String::new() };
                return xml_resp(req, 200, format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount><MaxKeys>{}</MaxKeys><IsTruncated>{}</IsTruncated>{}{}{}</ListBucketResult>",
                    xml_escape(&bucket), xml_escape(&prefix), count, max_keys, truncated, contents, common, next));
            }
            _ => return s3_error(req, 405, "MethodNotAllowed", "method not allowed"),
        }
    }

    // Object-level
    let key = seg[1..].join("/");
    // Multipart S3 style
    if method == Method::Post && query.contains_key("uploads") {
        if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return s3_error(req, 403, "AccessDenied", "write required"); }
        let upload_id = random_hex(16);
        let dir = state.cfg.data_dir.join("multipart").join(&upload_id);
        let _ = fs::create_dir_all(dir.join("parts"));
        let meta = MultipartMeta { bucket: bucket.clone(), key: key.clone(),
            content_type: header(&req, "Content-Type").unwrap_or_else(|| "application/octet-stream".into()),
            created: now() };
        let _ = fs::write(dir.join("meta.json"), serde_json::to_string(&meta).unwrap());
        return xml_resp(req, 200, format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><InitiateMultipartUploadResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>{}</Bucket><Key>{}</Key><UploadId>{}</UploadId></InitiateMultipartUploadResult>",
            xml_escape(&bucket), xml_escape(&key), upload_id));
    }
    if let Some(upload_id) = query.get("uploadId").cloned() {
        if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return s3_error(req, 403, "AccessDenied", "write required"); }
        if !upload_id.chars().all(|c| c.is_ascii_hexdigit()) {
            return s3_error(req, 400, "InvalidArgument", "bad uploadId");
        }
        let dir = state.cfg.data_dir.join("multipart").join(&upload_id);
        let meta: Option<MultipartMeta> = fs::read_to_string(dir.join("meta.json")).ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let Some(meta) = meta else { return s3_error(req, 404, "NoSuchUpload", "upload not found"); };
        if !key_prefix_allows(&access_key, &meta.key) { return s3_error(req, 403, "AccessDenied", "write required"); }
        if method == Method::Put {
            let Some(part) = query.get("partNumber").and_then(|v| v.parse::<u32>().ok()) else {
                return s3_error(req, 400, "InvalidArgument", "partNumber required");
            };
            let part_path = dir.join("parts").join(part.to_string());
            let tmp = dir.join("parts").join(format!("{}.tmp{}", part, random_hex(4)));
            let mut hasher = Sha256::new();
            {
                let mut f = match File::create(&tmp) { Ok(f) => f, Err(e) => return s3_error(req, 500, "InternalError", &e.to_string()) };
                let mut buf = [0u8; 65536];
                loop {
                    match req.as_reader().read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => { hasher.update(&buf[..n]); let _ = f.write_all(&buf[..n]); }
                        Err(e) => return s3_error(req, 500, "InternalError", &e.to_string()),
                    }
                }
            }
            let _ = fs::rename(&tmp, &part_path);
            let mut resp = Response::empty(StatusCode(200));
            for h in cors_headers(&req) { resp.add_header(h); }
            resp.add_header(Header::from_bytes(&b"ETag"[..],
                format!("\"{}\"", hex(&hasher.finalize())).as_bytes()).unwrap());
            let _ = req.respond(resp);
            return;
        }
        if method == Method::Post {
            let body = String::from_utf8_lossy(&read_body(&mut req, 1_000_000).unwrap_or_default()).into_owned();
            let mut parts: Vec<u32> = Vec::new();
            for chunk in body.split("<PartNumber>").skip(1) {
                if let Some(end) = chunk.find("</PartNumber>") {
                    if let Ok(n) = chunk[..end].trim().parse() { parts.push(n); }
                }
            }
            parts.sort_unstable(); parts.dedup();
            struct PartReader { files: std::collections::VecDeque<File> }
            impl Read for PartReader {
                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    loop {
                        match self.files.front_mut() {
                            None => return Ok(0),
                            Some(f) => { let n = f.read(buf)?;
                                if n == 0 { self.files.pop_front(); } else { return Ok(n); } }
                        }
                    }
                }
            }
            let mut files = std::collections::VecDeque::new();
            for p in &parts {
                match File::open(dir.join("parts").join(p.to_string())) {
                    Ok(f) => files.push_back(f),
                    Err(_) => return s3_error(req, 400, "InvalidPart", &format!("missing part {}", p)),
                }
            }
            let mut reader = PartReader { files };
            return match store_stream(&state, &meta.bucket, &meta.key, &meta.content_type, &mut reader) {
                Ok(m) => {
                    let _ = fs::remove_dir_all(&dir);
                    xml_resp(req, 200, format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><CompleteMultipartUploadResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Location>/{}/{}</Location><Bucket>{}</Bucket><Key>{}</Key><ETag>\"{}\"</ETag></CompleteMultipartUploadResult>",
                        xml_escape(&meta.bucket), xml_escape(&meta.key),
                        xml_escape(&meta.bucket), xml_escape(&meta.key), m.etag))
                }
                Err(e) => s3_error(req, 500, "InternalError", &e.to_string()),
            };
        }
        if method == Method::Delete {
            let _ = fs::remove_dir_all(&dir);
            let mut resp = Response::empty(StatusCode(204));
            for h in cors_headers(&req) { resp.add_header(h); }
            let _ = req.respond(resp);
            return;
        }
        return s3_error(req, 405, "MethodNotAllowed", "method not allowed");
    }

    if query.contains_key("tagging") {
        if !key_prefix_allows(&access_key, &key) { return s3_error(req, 403, "AccessDenied", "access denied"); }
        let Some(mut meta) = state.latest_meta(&bucket, &key, None) else {
            return s3_error(req, 404, "NoSuchKey", "object not found");
        };
        match method {
            Method::Get => {
                if !perm.can_read() { return s3_error(req, 403, "AccessDenied", "read required"); }
                let tags: String = meta.tags.iter().map(|(k,v)| format!("<Tag><Key>{}</Key><Value>{}</Value></Tag>", xml_escape(k), xml_escape(v))).collect();
                return xml_resp(req, 200, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Tagging xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><TagSet>{}</TagSet></Tagging>", tags));
            }
            Method::Put => {
                if !perm.can_write() { return s3_error(req, 403, "AccessDenied", "write required"); }
                let body = String::from_utf8_lossy(&read_body(&mut req, 65536).unwrap_or_default()).into_owned();
                meta.tags.clear();
                for chunk in body.split("<Tag>").skip(1) {
                    let k = chunk.split("<Key>").nth(1).and_then(|x| x.split("</Key>").next()).unwrap_or("");
                    let v = chunk.split("<Value>").nth(1).and_then(|x| x.split("</Value>").next()).unwrap_or("");
                    if !k.is_empty() { meta.tags.insert(xml_unescape(k), xml_unescape(v)); }
                }
                let (_d, mp) = state.object_paths(&bucket, &key, &meta.version_id);
                let _ = fs::write(&mp, serde_json::to_string(&meta).unwrap());
                let mut resp = Response::empty(StatusCode(200));
                for h in cors_headers(&req) { resp.add_header(h); }
                let _ = req.respond(resp); return;
            }
            Method::Delete => {
                if !perm.can_write() { return s3_error(req, 403, "AccessDenied", "write required"); }
                meta.tags.clear();
                let (_d, mp) = state.object_paths(&bucket, &key, &meta.version_id);
                let _ = fs::write(&mp, serde_json::to_string(&meta).unwrap());
                let mut resp = Response::empty(StatusCode(204));
                for h in cors_headers(&req) { resp.add_header(h); }
                let _ = req.respond(resp); return;
            }
            _ => return s3_error(req, 405, "MethodNotAllowed", "method not allowed"),
        }
    }
    match method {
        Method::Put => {
            if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return s3_error(req, 403, "AccessDenied", "write required"); }
            if !state.bucket_dir(&bucket).is_dir() {
                return s3_error(req, 404, "NoSuchBucket", "bucket not found");
            }
            // CopyObject
            if let Some(src) = header(&req, "x-amz-copy-source") {
                let src = url_decode(src.trim_start_matches('/'));
                let Some((sb, sk)) = src.split_once('/') else {
                    return s3_error(req, 400, "InvalidArgument", "bad copy source");
                };
                // A scoped key may only copy from inside its own scope
                // (or from a public source); admin is unrestricted.
                if perm != Perm::Admin && !public_allowed(&state, sb, sk)
                    && !(sb == bucket && key_prefix_allows(&access_key, sk)) {
                    return s3_error(req, 403, "AccessDenied", "copy source outside key scope");
                }
                let Some(m) = state.latest_meta(sb, sk, None) else {
                    return s3_error(req, 404, "NoSuchKey", "copy source not found");
                };
                let mut f = match object_reader(&state, sb, &m) {
                    Ok(f) => f, Err(_) => return s3_error(req, 404, "NoSuchKey", "copy source data missing"),
                };
                return match store_stream(&state, &bucket, &key, &m.content_type, &mut f) {
                    Ok(nm) => xml_resp(req, 200, format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><CopyObjectResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><LastModified>{}</LastModified><ETag>\"{}\"</ETag></CopyObjectResult>",
                        iso8601(nm.modified), nm.etag)),
                    Err(e) => s3_error(req, 500, "InternalError", &e.to_string()),
                };
            }
            let ct = header(&req, "Content-Type").unwrap_or_else(|| "application/octet-stream".into());
            struct ReqReader<'a>(&'a mut Request);
            impl Read for ReqReader<'_> {
                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.0.as_reader().read(buf) }
            }
            let cc = header(&req, "Cache-Control").unwrap_or_default();
            let incoming: u64 = header(&req, "Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
            if quota_exceeded(&state, &bucket, &req, &query, incoming) {
                return s3_error(req, 413, "QuotaExceeded", "per-key quota exceeded");
            }
            let mut metadata = HashMap::new();
            for h in req.headers() {
                let n = h.field.as_str().as_str().to_ascii_lowercase();
                if let Some(k) = n.strip_prefix("x-amz-meta-") { metadata.insert(k.to_string(), h.value.as_str().to_string()); }
            }
            let mut reader = ReqReader(&mut req);
            match store_stream_full(&state, &bucket, &key, &ct, &cc, metadata, &mut reader) {
                Ok(m) => {
                    let mut resp = Response::empty(StatusCode(200));
                    for h in cors_headers(&req) { resp.add_header(h); }
                    resp.add_header(Header::from_bytes(&b"ETag"[..], format!("\"{}\"", m.etag).as_bytes()).unwrap());
                    resp.add_header(Header::from_bytes(&b"x-amz-version-id"[..], m.version_id.as_bytes()).unwrap());
                    let _ = req.respond(resp);
                }
                Err(e) => s3_error(req, 500, "InternalError", &e.to_string()),
            }
        }
        Method::Get | Method::Head => {
            let allowed = (perm.can_read() && key_prefix_allows(&access_key, &key))
                || public_allowed(&state, &bucket, &key)
                || library_cookie_allows(&state, &req, &bucket, &key);
            if !allowed {
                return s3_error(req, 403, "AccessDenied", "read required");
            }
            let version = query.get("versionId").map(|v| v.as_str());
            let Some(meta) = state.latest_meta(&bucket, &key, version) else {
                return s3_error(req, 404, "NoSuchKey", "object not found");
            };
            if meta.delete_marker && version.is_none() {
                return s3_error(req, 404, "NoSuchKey", "object not found");
            }
            let mut file = match object_reader(&state, &bucket, &meta) {
                Ok(f) => f, Err(_) => return s3_error(req, 404, "NoSuchKey", "object data missing"),
            };
            let range = header(&req, "Range").and_then(|h| parse_range(&h, meta.size));
            let (start, end, status) = match range {
                Some((s, e)) => (s, e, 206),
                None => (0, meta.size.saturating_sub(1), 200),
            };
            let len = if meta.size == 0 { 0 } else { end - start + 1 };
            if start > 0 { let _ = io::copy(&mut file.by_ref().take(start), &mut io::sink()); }
            let reader: Box<dyn Read + Send> = if method == Method::Head {
                Box::new(io::empty())
            } else { Box::new(file.take(len)) };
            let mut resp = Response::new(StatusCode(status), cors_headers(&req), reader, Some(len as usize), None)
                .with_chunked_threshold(usize::MAX);
            resp.add_header(Header::from_bytes(&b"Content-Type"[..], meta.content_type.as_bytes()).unwrap());
            resp.add_header(Header::from_bytes(&b"ETag"[..], format!("\"{}\"", meta.etag).as_bytes()).unwrap());
            resp.add_header(Header::from_bytes(&b"Accept-Ranges"[..], &b"bytes"[..]).unwrap());
            for (k, v) in &meta.metadata {
                if let Ok(h) = Header::from_bytes(format!("x-amz-meta-{}", k).as_bytes(), v.as_bytes()) { resp.add_header(h); }
            }
            resp.add_header(Header::from_bytes(&b"x-amz-version-id"[..], meta.version_id.as_bytes()).unwrap());
            if !meta.cache_control.is_empty() {
                resp.add_header(Header::from_bytes(&b"Cache-Control"[..], meta.cache_control.as_bytes()).unwrap());
            } else if state.bucket_config(&bucket).public_read {
                resp.add_header(Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=300"[..]).unwrap());
            }
            resp.add_header(Header::from_bytes(&b"Last-Modified"[..], iso8601(meta.modified).as_bytes()).unwrap());
            resp.add_header(Header::from_bytes(&b"Content-Length"[..], len.to_string().as_bytes()).unwrap());
            if status == 206 {
                resp.add_header(Header::from_bytes(&b"Content-Range"[..],
                    format!("bytes {}-{}/{}", start, end, meta.size).as_bytes()).unwrap());
            }
            let _ = req.respond(resp);
        }
        Method::Delete => {
            if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return s3_error(req, 403, "AccessDenied", "write required"); }
            if let Some(m) = state.latest_meta(&bucket, &key, query.get("versionId").map(|v| v.as_str())) {
                if is_locked(&m) { return s3_error(req, 403, "ObjectLocked", "object locked (retention/legal hold)"); }
            }
            if let Some(version) = query.get("versionId") {
                let (d, mp) = state.object_paths(&bucket, &key, version);
                let _ = fs::remove_file(d); let _ = fs::remove_file(mp);
            } else if state.bucket_config(&bucket).versioning {
                let version_id = random_hex(12);
                let (_d, meta_path) = state.object_paths(&bucket, &key, &version_id);
                let _ = fs::create_dir_all(state.objects_dir(&bucket));
                let seq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
                let marker = ObjectMeta { key: key.clone(), size: 0, etag: String::new(),
                    content_type: String::new(), modified: now(), version_id,
                    seq, delete_marker: true, cache_control: String::new(), metadata: HashMap::new(), tags: HashMap::new(), deduped: false, encoding: String::new(), stored_size: 0, retain_until: 0, legal_hold: false, tier: String::new() };
                let _ = fs::write(&meta_path, serde_json::to_string(&marker).unwrap());
            } else if let Some(m) = state.latest_meta(&bucket, &key, None) {
                let (d, mp) = state.object_paths(&bucket, &key, &m.version_id);
                let _ = fs::remove_file(d); let _ = fs::remove_file(mp);
            }
            let mut resp = Response::empty(StatusCode(204));
            for h in cors_headers(&req) { resp.add_header(h); }
            let _ = req.respond(resp);
        }
        _ => s3_error(req, 405, "MethodNotAllowed", "method not allowed"),
    }
}

fn vhost_bucket(host: &str, public_host: &str) -> Option<String> {
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    let suffix = format!(".{}", public_host);
    let prefix = host.strip_suffix(&suffix)?;
    if valid_bucket(prefix) && !prefix.contains('.') { Some(prefix.to_string()) } else { None }
}
fn audit(state: &State, method: &str, path: &str, key_id: Option<&str>, remote: &str) {
    // Phase 30: append-only JSONL audit log with size rotation (10 MB, keep .1).
    let path_file = state.cfg.data_dir.join("audit.log");
    if let Ok(m) = fs::metadata(&path_file) {
        if m.len() > 10_000_000 {
            let _ = fs::rename(&path_file, state.cfg.data_dir.join("audit.log.1"));
        }
    }
    let line = serde_json::json!({"ts": now(), "method": method, "path": path,
        "key_id": key_id.unwrap_or(""), "remote": remote}).to_string();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path_file) {
        let _ = writeln!(f, "{}", line);
    }
}
fn handle(state: Arc<State>, mut req: Request) {
    let method = req.method().clone();
    let url = req.url().to_string();
    let (path_raw, qs) = match url.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (url.clone(), String::new()),
    };
    let query = parse_query(&qs);
    let path = url_decode(&path_raw);
    let mut seg: Vec<String> = path.trim_matches('/').split('/').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
    // Phase 20: virtual-host-style bucket.host/key (path-style still works).
    // Reserved library paths stay path-style even on a bucket host.
    let vhost = header(&req, "Host").and_then(|h| vhost_bucket(&h, &state.cfg.public_host));
    if !matches!(seg.first().map(|s| s.as_str()), Some("api") | Some("setup") | Some("library") | Some("dukani")) {
        if let Some(b) = &vhost {
            if seg.first() != Some(b) { seg.insert(0, b.clone()); }
        }
    }
    let wants_html = header(&req, "Accept")
        .map(|v| v.to_ascii_lowercase().contains("text/html")).unwrap_or(false);
    let browser_get = wants_html && matches!(method, Method::Get | Method::Head);

    let key_id = request_key_id(&req, &query);
    if let Some(id) = &key_id {
        let mut keys = state.keys.lock().unwrap();
        if let Some(k) = keys.iter_mut().find(|k| &k.id == id) { k.requests += 1; }
    }
    if method != Method::Options && seg != ["healthz"] && seg.first().map(|s| s.as_str()) != Some("setup") {
        let remote = req.remote_addr().map(|a| a.to_string()).unwrap_or_default();
        audit(&state, &format!("{:?}", method).to_uppercase(), &path, key_id.as_deref(), &remote);
    }
    if method == Method::Options {
        let mut resp = Response::empty(StatusCode(204));
        for h in cors_headers(&req) { resp.add_header(h); }
        let _ = req.respond(resp);
        return;
    }

    // S3 ListBuckets is GET / with SigV4 auth
    if seg.is_empty() && (header(&req, "Authorization").map(|v| v.starts_with("AWS4")).unwrap_or(false)
        || query.contains_key("X-Amz-Algorithm")) {
        return handle_s3(state, req, seg, query, path_raw);
    }
    // Browser root = public library; curl/API root stays JSON below.
    if seg.is_empty() && browser_get {
        return library_index(&state, req);
    }
    // Health / root
    if seg.is_empty() || seg == ["healthz"] {
        return json(req, 200, serde_json::json!({
            "service": "tinybucket", "version": VERSION, "ok": true,
            "rss_kb": rss_kb(), "uptime_s": now() - state.started
        }));
    }
    // One-time setup PDF download: serves once, then deletes the file.
    if seg.len() == 2 && seg[0] == "setup" {
        if method != Method::Get { return err(req, 405, "method not allowed"); }
        let token = &seg[1];
        if !(32..=128).contains(&token.len()) || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return err(req, 404, "setup link not found or already used");
        }
        let file = state.cfg.data_dir.join("setup").join(format!("{}.pdf", sha256_hex(token.as_bytes())));
        let meta = match fs::metadata(&file) { Ok(m) => m, Err(_) =>
            return err(req, 404, "setup link not found or already used") };
        let age = meta.modified().ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .map(|d| d.as_secs()).unwrap_or(0);
        if age > 86400 { let _ = fs::remove_file(&file);
            return err(req, 410, "setup link expired - regenerate via POST /api/admin/setup-link"); }
        let bytes = fs::read(&file).unwrap_or_default();
        let _ = fs::remove_file(&file); // one-time: deleted before responding
        let mut resp = Response::from_data(bytes).with_status_code(200);
        for (k, v) in [("Content-Type", "application/pdf"),
                       ("Content-Disposition", "attachment; filename=\"tinybucket-setup.pdf\""),
                       ("Cache-Control", "no-store")] {
            resp.add_header(Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
        }
        let _ = req.respond(resp);
        return;
    }
    // Admin: generate a one-time setup PDF link for a linked domain.
    if seg == ["api", "admin", "setup-link"] {
        if method != Method::Post { return err(req, 405, "method not allowed"); }
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let domain = v["domain"].as_str().unwrap_or(&state.cfg.public_host).trim().to_lowercase();
        if !valid_domain(&domain) { return err(req, 400, "invalid domain"); }
        let dashboard = v["dashboard"].as_str().unwrap_or("").trim().to_string();
        let pdf = make_pdf(&setup_pdf_lines(&domain, &dashboard, &state.admin_key()));
        let dir = state.cfg.data_dir.join("setup");
        let _ = fs::create_dir_all(&dir);
        let token = random_hex(32);
        let file = dir.join(format!("{}.pdf", sha256_hex(token.as_bytes())));
        if fs::write(&file, &pdf).is_err() { return err(req, 500, "cannot write setup pdf"); }
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt;
          let _ = fs::set_permissions(&file, fs::Permissions::from_mode(0o600)); }
        return json(req, 201, serde_json::json!({
            "domain": domain, "one_time_path": format!("/setup/{}", token),
            "one_time_url": format!("https://{}/setup/{}", domain, token),
            "expires_in_hours": 24, "deleted_after_first_download": true
        }));
    }
    // Library private access: enter a scoped key, get a signed cookie.
    if seg == ["library", "access"] && method == Method::Post {
        return library_access_post(&state, req);
    }
    // Public visual library (GET/HEAD only; writes still go to S3/API).
    if matches!(method, Method::Get | Method::Head) && seg.first().map(|s| s.as_str()) == Some("library") {
        if seg.len() == 1 { return library_index(&state, req); }
        if seg[1] == "access" {
            if seg.len() == 2 { return library_access_page(req, 200, None, ""); }
            if seg.len() == 3 && seg[2] == "logout" { return library_access_logout(req); }
            return library_access_page(req, 404, None, "");
        }
        let bucket = seg[1].clone();
        let prefix = seg[2..].join("/");
        let base = format!("/library/{}", bucket);
        let object_base = format!("/{}", bucket);
        return library_browse(&state, req, &bucket, &prefix, &base, &object_base, None);
    }
    if matches!(method, Method::Get | Method::Head) && seg.first().map(|s| s.as_str()) == Some("dukani") {
        // Short public shelf for Dukani POS downloads.
        let bucket = if state.bucket_dir("dukani-pos-ota").is_dir() {
            "dukani-pos-ota"
        } else { "dukani" };
        let prefix = seg[1..].join("/");
        return library_browse(&state, req, bucket, &prefix, "/dukani",
            &format!("/{}", bucket), Some("Dukani POS Library"));
    }
    if method == Method::Get && seg.first().map(|s| s.as_str()) == Some("api")
        && seg.get(1).map(|s| s.as_str()) == Some("library") {
        let prefix = query.get("prefix").cloned().unwrap_or_default();
        return library_json(&state, req, seg.get(2).map(|s| s.as_str()), &prefix);
    }
    // Browser visit to a public bucket/folder URL = library shelf.
    // Exact object URLs still download; S3 query/auth requests still get XML.
    if browser_get && !seg.is_empty() && seg[0] != "api" && seg[0] != "setup"
        && seg[0] != "healthz"
        && !query.contains_key("list-type") && !query.contains_key("prefix")
        && !query.contains_key("delimiter") && !query.contains_key("versionId")
        && !query.contains_key("X-Amz-Algorithm")
        && !header(&req, "Authorization").map(|v| v.starts_with("AWS4")).unwrap_or(false)
    {
        let bucket = seg[0].clone();
        let key = seg[1..].join("/");
        if valid_bucket(&bucket) && state.bucket_dir(&bucket).is_dir()
            && !bucket_is_public(&state, &bucket)
            && (key.is_empty() || path_raw.ends_with('/'))
        {
            // Browser folder visit to a private bucket: library browse
            // shows the shelf only with a valid private-access cookie,
            // otherwise a plain 404 with no listing.
            let is_vhost = vhost.as_deref() == Some(bucket.as_str());
            let base = if is_vhost { String::new() } else { format!("/{}", bucket) };
            return library_browse(&state, req, &bucket, &key, &base, &base, None);
        }
        if valid_bucket(&bucket) && state.bucket_dir(&bucket).is_dir()
            && bucket_is_public(&state, &bucket)
        {
            let exact_object = !key.is_empty() && !path_raw.ends_with('/')
                && state.latest_meta(&bucket, &key, None)
                    .map(|m| !m.delete_marker).unwrap_or(false);
            let prefix = if key.is_empty() { String::new() }
                else { format!("{}/", key.trim_end_matches('/')) };
            let access = library_access_key(&state, &req).filter(|k| k.bucket == bucket);
            let is_folder = key.is_empty()
                || !visible_objects(&state, &bucket, &prefix).is_empty()
                || access.as_ref().map(|k| {
                    state.list_objects(&bucket, &prefix).iter().any(|o| k.allows_object(&o.key))
                        || (!k.prefix.is_empty()
                            && (prefix.starts_with(&k.prefix) || k.prefix.starts_with(&prefix)))
                }).unwrap_or(false);
            if !exact_object && is_folder {
                let is_vhost = vhost.as_deref() == Some(bucket.as_str());
                let base = if is_vhost { String::new() } else { format!("/{}", bucket) };
                let object_base = if is_vhost { String::new() } else { format!("/{}", bucket) };
                let title = if bucket == "dukani-pos-ota" {
                    Some("Dukani POS Library")
                } else { None };
                return library_browse(&state, req, &bucket, &prefix, &base, &object_base, title);
            }
        }
    }
    if !seg.is_empty() && seg[0] != "api" {
        return handle_s3(state, req, seg, query, path_raw);
    }
    if seg == ["api", "stats"] {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let mut buckets = 0u64; let mut objects = 0u64; let mut bytes = 0u64;
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    buckets += 1;
                    for o in state.list_objects(&e.file_name().to_string_lossy(), "") {
                        objects += 1; bytes += o.size;
                    }
                }
            }
        }
        return json(req, 200, serde_json::json!({
            "buckets": buckets, "objects": objects, "bytes": bytes,
            "rss_kb": rss_kb(), "version": VERSION, "uptime_s": now() - state.started
        }));
    }

    // Buckets admin
    if seg == ["api", "buckets"] {
        match method {
            Method::Get => {
                let (perm, access_key) = auth_with_key(&state, &req, None);
                if perm == Perm::None { return err(req, 403, "auth required"); }
                let mut names = Vec::new();
                if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
                    for e in rd.flatten() {
                        if e.path().is_dir() { names.push(e.file_name().to_string_lossy().into_owned()); }
                    }
                }
                // Scoped keys list only their own bucket (name, counts,
                // bytes, flags); admin lists all. Fail closed if unknown.
                if perm != Perm::Admin {
                    let own = scoped_bucket_name(&state, &req, None);
                    names.retain(|n| Some(n) == own.as_ref());
                }
                names.sort();
                let list: Vec<_> = names.iter().map(|n| {
                    let objs = filter_key_prefix(state.list_objects(n, ""), &access_key, |o| &o.key);
                    let cfg = state.bucket_config(n);
                    // Admin/scoped list must say WHY a bucket may not show
                    // in /library: private buckets are admin-only, partly
                    // public ones expose only their public prefixes.
                    let visibility = if cfg.public_read { "public" }
                        else if !cfg.public_prefixes.is_empty() { "partial" }
                        else { "private" };
                    serde_json::json!({"name": n, "objects": objs.len(),
                        "bytes": objs.iter().map(|o| o.size).sum::<u64>(),
                        "versioning": cfg.versioning, "public_read": cfg.public_read,
                        "public_prefixes": cfg.public_prefixes,
                        "library_visible": cfg.public_read || !cfg.public_prefixes.is_empty(),
                        "visibility": visibility,
                        "config_present": state.bucket_dir(n).join("config.json").exists()})
                }).collect();
                return json(req, 200, serde_json::json!({"buckets": list}));
            }
            Method::Post => {
                if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let name = v["name"].as_str().unwrap_or("").to_string();
                if !valid_bucket(&name) { return err(req, 400, "invalid bucket name (lowercase, digits, -, 3-63)"); }
                let _ = fs::create_dir_all(state.objects_dir(&name));
                state.ensure_bucket_config(&name);
                let cfg = state.bucket_config(&name);
                return json(req, 201, serde_json::json!({"name": name, "created": true,
                    "public_read": cfg.public_read, "public_prefixes": cfg.public_prefixes,
                    "library_visible": cfg.public_read || !cfg.public_prefixes.is_empty(),
                    "note": "New buckets are private by default and appear in /library only after public_read or a public prefix is set."}));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }
    if seg.len() == 3 && seg[0] == "api" && seg[1] == "buckets" && method == Method::Delete {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let name = &seg[2];
        if !valid_bucket(name) { return err(req, 400, "invalid bucket"); }
        let force = query.get("force").map(|v| v == "1" || v == "true").unwrap_or(false);
        if !force && !state.list_objects(name, "").is_empty() {
            return err(req, 409, "bucket not empty (use ?force=1)");
        }
        let _ = fs::remove_dir_all(state.bucket_dir(name));
        return json(req, 200, serde_json::json!({"deleted": name}));
    }

    // Bucket versioning config + version list
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "versioning" {
        let bucket = seg[2].clone();
        if !valid_bucket(&bucket) || !state.bucket_dir(&bucket).is_dir() {
            return err(req, 404, "bucket not found");
        }
        match method {
            Method::Get => {
                if !auth(&state, &req, Some(&bucket)).can_read() { return err(req, 403, "read required"); }
                let cfg = state.bucket_config(&bucket);
                return json(req, 200, serde_json::json!({"bucket": bucket, "versioning": cfg.versioning, "public_read": cfg.public_read}));
            }
            Method::Put => {
                if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let mut cfg = state.bucket_config(&bucket);
                if let Some(b) = v["enabled"].as_bool() { cfg.versioning = b; }
                if let Some(b) = v["public_read"].as_bool() { cfg.public_read = b; }
                state.save_bucket_config(&bucket, &cfg);
                return json(req, 200, serde_json::json!({"bucket": bucket, "versioning": cfg.versioning, "public_read": cfg.public_read}));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "versions" && method == Method::Get {
        let bucket = seg[2].clone();
        let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
        if !perm.can_read() { return err(req, 403, "read required"); }
        let prefix = query.get("prefix").cloned().unwrap_or_default();
        let versions = filter_key_prefix(state.all_versions(&bucket, &prefix), &access_key, |v| &v.key);
        return json(req, 200, serde_json::json!({"bucket": bucket, "versions": versions}));
    }

    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "policy" {
        let bucket = seg[2].clone();
        if method == Method::Put {
            if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
            let body = read_body(&mut req, 65536).unwrap_or_default();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let mut cfg = state.bucket_config(&bucket);
            cfg.public_prefixes = v["public_prefixes"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            if let Some(b) = v["public_read"].as_bool() { cfg.public_read = b; }
            state.save_bucket_config(&bucket, &cfg);
            return json(req, 200, serde_json::json!({"bucket": bucket, "public_read": cfg.public_read, "public_prefixes": cfg.public_prefixes}));
        }
        if method == Method::Get {
            let cfg = state.bucket_config(&bucket);
            return json(req, 200, serde_json::json!({"bucket": bucket, "public_read": cfg.public_read, "public_prefixes": cfg.public_prefixes, "deny_by_default": true}));
        }
    }
    // Phase 32: snapshot manifests (named restore points)
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "snapshots" {
        let bucket = seg[2].clone();
        if !valid_bucket(&bucket) || !state.bucket_dir(&bucket).is_dir() { return err(req, 404, "bucket not found"); }
        let dir = state.bucket_dir(&bucket).join("snapshots");
        match method {
            Method::Post => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                if !perm.can_write() { return err(req, 403, "write required"); }
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let name = v["name"].as_str().unwrap_or("").to_string();
                let prefix = v["prefix"].as_str().unwrap_or("").to_string();
                let id = format!("{}-{}", now(), random_hex(4));
                let objs = filter_key_prefix(state.list_objects(&bucket, &prefix), &access_key, |o| &o.key);
                let manifest = serde_json::json!({"id": id, "name": name, "bucket": bucket,
                    "prefix": prefix, "created": now(),
                    "objects": objs.iter().map(|o| serde_json::json!({"key": o.key, "size": o.size,
                        "etag": o.etag, "version_id": o.version_id, "modified": o.modified})).collect::<Vec<_>>(),
                    "total_bytes": objs.iter().map(|o| o.size).sum::<u64>()});
                let _ = fs::create_dir_all(&dir);
                let _ = fs::write(dir.join(format!("{}.json", id)), manifest.to_string());
                return json(req, 201, manifest);
            }
            Method::Get => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                if !perm.can_read() { return err(req, 403, "read required"); }
                let mut out = Vec::new();
                if let Ok(rd) = fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        if let Ok(t) = fs::read_to_string(e.path()) {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                                // Prefix-scoped keys only see snapshots taken
                                // inside their own scope.
                                if let Some(k) = &access_key {
                                    if !k.prefix.is_empty()
                                        && !v["prefix"].as_str().unwrap_or("").starts_with(&k.prefix) {
                                        continue;
                                    }
                                }
                                out.push(serde_json::json!({"id": v["id"], "name": v["name"],
                                    "created": v["created"], "total_bytes": v["total_bytes"],
                                    "objects": v["objects"].as_array().map(|a| a.len()).unwrap_or(0)}));
                            }
                        }
                    }
                }
                out.sort_by_key(|v| v["created"].as_u64().unwrap_or(0));
                return json(req, 200, serde_json::json!({"bucket": bucket, "snapshots": out}));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }
    if seg.len() == 5 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "snapshots" {
        let bucket = seg[2].clone(); let id = seg[4].clone();
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { return err(req, 400, "bad snapshot id"); }
        let file = state.bucket_dir(&bucket).join("snapshots").join(format!("{}.json", id));
        match method {
            Method::Get => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                if !perm.can_read() { return err(req, 403, "read required"); }
                match fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
                    Some(mut v) => {
                        if let Some(k) = &access_key {
                            if !k.prefix.is_empty() {
                                if let Some(objs) = v["objects"].as_array() {
                                    let kept: Vec<serde_json::Value> = objs.iter()
                                        .filter(|o| k.allows_object(o["key"].as_str().unwrap_or("")))
                                        .cloned().collect();
                                    v["total_bytes"] = serde_json::json!(
                                        kept.iter().map(|o| o["size"].as_u64().unwrap_or(0)).sum::<u64>());
                                    v["objects"] = serde_json::json!(kept);
                                }
                            }
                        }
                        return json(req, 200, v);
                    }
                    None => return err(req, 404, "snapshot not found"),
                }
            }
            Method::Delete => {
                if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
                let _ = fs::remove_file(&file);
                return json(req, 200, serde_json::json!({"deleted": id}));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "compression" {
        let bucket = seg[2].clone();
        if method == Method::Put {
            if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
            let body = read_body(&mut req, 65536).unwrap_or_default();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let mut cfg = state.bucket_config(&bucket);
            cfg.compression = v["enabled"].as_bool().unwrap_or(false);
            state.save_bucket_config(&bucket, &cfg);
            return json(req, 200, serde_json::json!({"bucket": bucket, "compression": cfg.compression, "encoding": "gzip"}));
        }
        if method == Method::Get {
            let cfg = state.bucket_config(&bucket);
            return json(req, 200, serde_json::json!({"bucket": bucket, "compression": cfg.compression, "encoding": "gzip"}));
        }
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && (seg[3] == "object-lock" || seg[3] == "legal-hold" || seg[3] == "webhook" || seg[3] == "placement" || seg[3] == "tiering") {
        let bucket = seg[2].clone();
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        if seg[3] == "object-lock" {
            if method == Method::Put {
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let mut cfg = state.bucket_config(&bucket);
                cfg.lock_days = v["lock_days"].as_u64().unwrap_or(0);
                state.save_bucket_config(&bucket, &cfg);
                return json(req, 200, serde_json::json!({"bucket": bucket, "lock_days": cfg.lock_days}));
            }
            let cfg = state.bucket_config(&bucket);
            return json(req, 200, serde_json::json!({"bucket": bucket, "lock_days": cfg.lock_days}));
        }
        if seg[3] == "webhook" {
            if method == Method::Put {
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let mut cfg = state.bucket_config(&bucket);
                cfg.webhook_url = v["url"].as_str().unwrap_or("").to_string();
                state.save_bucket_config(&bucket, &cfg);
                return json(req, 200, serde_json::json!({"bucket": bucket, "webhook_url": cfg.webhook_url}));
            }
            let cfg = state.bucket_config(&bucket);
            return json(req, 200, serde_json::json!({"bucket": bucket, "webhook_url": cfg.webhook_url}));
        }
        if seg[3] == "placement" {
            if method == Method::Put {
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let placement = v["placement"].as_str().unwrap_or("local").to_string();
                if !KNOWN_TIERS.contains(&placement.as_str()) { return err(req, 400, "unknown tier"); }
                let mut cfg = state.bucket_config(&bucket);
                cfg.placement = placement;
                state.save_bucket_config(&bucket, &cfg);
                return json(req, 200, serde_json::json!({"bucket": bucket, "placement": cfg.placement}));
            }
            let cfg = state.bucket_config(&bucket);
            let placement = if cfg.placement.is_empty() { "local".to_string() } else { cfg.placement };
            return json(req, 200, serde_json::json!({"bucket": bucket, "placement": placement, "tiers": KNOWN_TIERS}));
        }
        if seg[3] == "tiering" {
            // Policy format: "warm:30:drive,cold:90:telegram" (age days -> tier)
            if method == Method::Put {
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let mut cfg = state.bucket_config(&bucket);
                cfg.tier_policy = v["policy"].as_str().unwrap_or("").to_string();
                state.save_bucket_config(&bucket, &cfg);
                return json(req, 200, serde_json::json!({"bucket": bucket, "policy": cfg.tier_policy}));
            }
            let cfg = state.bucket_config(&bucket);
            let mut candidates = Vec::new();
            for rule in cfg.tier_policy.split(',').filter(|r| !r.is_empty()) {
                let parts: Vec<&str> = rule.split(':').collect();
                if parts.len() != 3 { continue; }
                let days: u64 = parts[1].parse().unwrap_or(0);
                let cutoff = now().saturating_sub(days * 86400);
                for o in state.list_objects(&bucket, "") {
                    if o.modified <= cutoff && o.tier != parts[2] {
                        candidates.push(serde_json::json!({"key": o.key, "size": o.size,
                            "age_days": (now() - o.modified) / 86400,
                            "from_tier": if o.tier.is_empty() { "local".to_string() } else { o.tier.clone() },
                            "to_tier": parts[2], "stage": parts[0]}));
                    }
                }
            }
            return json(req, 200, serde_json::json!({"bucket": bucket, "policy": cfg.tier_policy,
                "candidates": candidates,
                "note": "planner only: move bytes with scripts/tier-*.py, then mark via POST /api/buckets/:b/tier-mark"}));
        }
        // legal-hold {key, hold}
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let key = v["key"].as_str().unwrap_or("").to_string();
        let hold = v["hold"].as_bool().unwrap_or(true);
        match state.latest_meta(&bucket, &key, None) {
            Some(mut m) => {
                m.legal_hold = hold;
                let (_d, mp) = state.object_paths(&bucket, &key, &m.version_id);
                let _ = fs::write(&mp, serde_json::to_string(&m).unwrap());
                return json(req, 200, serde_json::json!({"bucket": bucket, "key": key, "legal_hold": hold}));
            }
            None => return err(req, 404, "object not found"),
        }
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "tier-mark" && method == Method::Post {
        let bucket = seg[2].clone();
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let key = v["key"].as_str().unwrap_or("").to_string();
        let tier = v["tier"].as_str().unwrap_or("").to_string();
        if !KNOWN_TIERS.contains(&tier.as_str()) { return err(req, 400, "unknown tier"); }
        match state.latest_meta(&bucket, &key, None) {
            Some(mut m) => {
                m.tier = tier.clone();
                let (_d, mp) = state.object_paths(&bucket, &key, &m.version_id);
                let _ = fs::write(&mp, serde_json::to_string(&m).unwrap());
                return json(req, 200, serde_json::json!({"bucket": bucket, "key": key, "tier": tier}));
            }
            None => return err(req, 404, "object not found"),
        }
    }
    if seg == ["api", "admin", "scrub"] && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let only = v["bucket"].as_str().unwrap_or("").to_string();
        let mut checked = 0u64; let mut ok = 0u64; let mut bad: Vec<serde_json::Value> = Vec::new();
        let mut names = Vec::new();
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() { names.push(e.file_name().to_string_lossy().into_owned()); }
        }
        for name in names {
            if !only.is_empty() && name != only { continue; }
            for m in state.all_versions(&name, "") {
                if m.delete_marker { continue; }
                checked += 1;
                match object_reader(&state, &name, &m) {
                    Ok(mut r) => {
                        let mut hasher = Sha256::new(); let mut buf = [0u8; 65536]; let mut size = 0u64;
                        loop { match r.read(&mut buf) { Ok(0) => break, Ok(n) => { hasher.update(&buf[..n]); size += n as u64; } Err(_) => break } }
                        let digest = hex(&hasher.finalize());
                        if digest == m.etag && size == m.size { ok += 1; }
                        else { bad.push(serde_json::json!({"bucket": name, "key": m.key, "version_id": m.version_id,
                            "expected_etag": m.etag, "actual_etag": digest, "expected_size": m.size, "actual_size": size})); }
                    }
                    Err(e) => bad.push(serde_json::json!({"bucket": name, "key": m.key,
                        "version_id": m.version_id, "error": e.to_string()})),
                }
            }
        }
        return json(req, 200, serde_json::json!({"checked": checked, "ok": ok, "corrupt": bad}));
    }
    if seg == ["api", "tiers", "health"] && method == Method::Get {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let mut per_tier: HashMap<String, (u64, u64)> = HashMap::new();
        let mut buckets_out = Vec::new();
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let cfg = state.bucket_config(&name);
                let objs = state.list_objects(&name, "");
                for o in &objs {
                    let t = if o.tier.is_empty() { "local".to_string() } else { o.tier.clone() };
                    let entry = per_tier.entry(t).or_insert((0, 0));
                    entry.0 += 1; entry.1 += o.size;
                }
                buckets_out.push(serde_json::json!({"bucket": name,
                    "placement": if cfg.placement.is_empty() { "local".to_string() } else { cfg.placement },
                    "tier_policy": cfg.tier_policy, "objects": objs.len()}));
            }
        }
        let tiers: Vec<_> = KNOWN_TIERS.iter().map(|t| {
            let (n, b) = per_tier.get(*t).cloned().unwrap_or((0, 0));
            serde_json::json!({"tier": t, "objects": n, "bytes": b,
                "credentials": "client-side env (scripts/tier-*.py), not stored on server"})
        }).collect();
        return json(req, 200, serde_json::json!({"tiers": tiers, "buckets": buckets_out}));
    }
    if seg == ["api", "dedup"] && method == Method::Get {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let mut logical = 0u64; let mut seen: HashMap<String, u64> = HashMap::new(); let mut objects = 0u64;
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                for o in state.list_objects(&name, "") {
                    objects += 1; logical += o.size;
                    seen.entry(o.etag.clone()).or_insert(o.size);
                }
            }
        }
        let unique: u64 = seen.values().sum();
        return json(req, 200, serde_json::json!({"objects": objects, "logical_bytes": logical,
            "unique_bytes": unique, "saved_bytes": logical.saturating_sub(unique)}));
    }
    if seg == ["api", "audit"] && method == Method::Get {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let tail: usize = query.get("tail").and_then(|v| v.parse().ok()).unwrap_or(100).min(1000);
        let text = fs::read_to_string(state.cfg.data_dir.join("audit.log")).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(tail);
        let entries: Vec<serde_json::Value> = lines[start..].iter()
            .filter_map(|l| serde_json::from_str(l).ok()).collect();
        return json(req, 200, serde_json::json!({"entries": entries}));
    }
    if seg == ["api", "usage"] && method == Method::Get {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let objs = state.list_objects(&name, "");
                out.push(serde_json::json!({"bucket": name, "objects": objs.len(), "bytes": objs.iter().map(|o| o.size).sum::<u64>()}));
            }
        }
        let keys: Vec<_> = { let ks = state.keys.lock().unwrap();
            ks.iter().map(|k| serde_json::json!({"id": k.id, "bucket": k.bucket, "quota_bytes": k.quota_bytes, "requests": k.requests})).collect() };
        return json(req, 200, serde_json::json!({"usage": out, "keys": keys}));
    }
    if seg == ["api", "admin", "lifecycle", "run"] && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let mut expired = 0u64; let mut aborted = 0u64;
        if let Ok(rd) = fs::read_dir(state.cfg.data_dir.join("buckets")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let cfg = state.bucket_config(&name);
                if cfg.lifecycle_expire_days > 0 {
                    let cutoff = now().saturating_sub(cfg.lifecycle_expire_days * 86400);
                    let versions = state.all_versions(&name, "");
                    let mut latest: HashMap<String, u64> = HashMap::new();
                    for v in &versions { let x = latest.entry(v.key.clone()).or_insert(0); if v.seq > *x { *x = v.seq; } }
                    for v in versions {
                        if v.modified < cutoff && latest.get(&v.key) != Some(&v.seq) && !is_locked(&v) {
                            let (d, mp) = state.object_paths(&name, &v.key, &v.version_id);
                            let _ = fs::remove_file(d); let _ = fs::remove_file(mp); expired += 1;
                        }
                    }
                }
                if cfg.abort_multipart_days > 0 {
                    let cutoff = now().saturating_sub(cfg.abort_multipart_days * 86400);
                    if let Ok(mrd) = fs::read_dir(state.cfg.data_dir.join("multipart")) {
                        for me in mrd.flatten() {
                            if let Ok(txt) = fs::read_to_string(me.path().join("meta.json")) {
                                if let Ok(m) = serde_json::from_str::<MultipartMeta>(&txt) {
                                    if m.bucket == name && m.created < cutoff {
                                        let _ = fs::remove_dir_all(me.path()); aborted += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        return json(req, 200, serde_json::json!({"expired_versions": expired, "aborted_multipart": aborted}));
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "lifecycle" {
        let bucket = seg[2].clone();
        if method == Method::Put {
            if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
            let body = read_body(&mut req, 65536).unwrap_or_default();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let mut cfg = state.bucket_config(&bucket);
            cfg.lifecycle_expire_days = v["expire_days"].as_u64().unwrap_or(0);
            cfg.abort_multipart_days = v["abort_multipart_days"].as_u64().unwrap_or(0);
            state.save_bucket_config(&bucket, &cfg);
            return json(req, 200, serde_json::json!({"bucket": bucket, "expire_days": cfg.lifecycle_expire_days, "abort_multipart_days": cfg.abort_multipart_days}));
        }
        if method == Method::Get {
            let cfg = state.bucket_config(&bucket);
            return json(req, 200, serde_json::json!({"bucket": bucket, "expire_days": cfg.lifecycle_expire_days, "abort_multipart_days": cfg.abort_multipart_days}));
        }
    }
    // Access keys admin
    if seg == ["api", "keys"] {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        match method {
            Method::Get => {
                let keys = state.keys.lock().unwrap();
                let list: Vec<_> = keys.iter().map(|k| serde_json::json!({
                    "id": k.id, "bucket": k.bucket, "permission": k.permission, "created": k.created, "quota_bytes": k.quota_bytes, "requests": k.requests, "flagged": k.flagged, "generation": k.generation.max(1), "rotated": k.rotated,
                    "label": k.label, "prefix": k.prefix, "expires": k.expires, "revoked": k.revoked
                })).collect();
                return json(req, 200, serde_json::json!({"keys": list}));
            }
            Method::Post => {
                let body = read_body(&mut req, 65536).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let bucket = v["bucket"].as_str().unwrap_or("").to_string();
                let permission = v["permission"].as_str().unwrap_or("readwrite").to_string();
                if !valid_bucket(&bucket) || !state.bucket_dir(&bucket).is_dir() {
                    return err(req, 400, "bucket does not exist");
                }
                if !["read", "write", "readwrite"].contains(&permission.as_str()) {
                    return err(req, 400, "permission must be read|write|readwrite");
                }
                let label: String = v["label"].as_str().unwrap_or("").trim().chars().take(200).collect();
                let prefix = v["prefix"].as_str().unwrap_or("").trim().to_string();
                if !valid_key_prefix(&prefix) {
                    return err(req, 400, "prefix must not start with / or contain ..");
                }
                // expires_at (unix) wins; else expires_in_days (0/absent = never).
                let expires = if !v["expires_at"].is_null() {
                    match v["expires_at"].as_u64() {
                        Some(x) => x,
                        None => return err(req, 400, "expires_at must be a unix timestamp"),
                    }
                } else if !v["expires_in_days"].is_null() {
                    match v["expires_in_days"].as_u64() {
                        Some(0) => 0,
                        Some(days) => match days.checked_mul(86400) {
                            Some(secs) => now().saturating_add(secs),
                            None => return err(req, 400, "expires_in_days too large"),
                        },
                        None => return err(req, 400, "expires_in_days must be a number of days"),
                    }
                } else { 0 };
                let id = format!("tb_{}", random_hex(8));
                let secret = random_hex(24);
                state.keys.lock().unwrap().push(AccessKey {
                    id: id.clone(), secret_hash: sha256_hex(secret.as_bytes()), secret: secret.clone(),
                    bucket: bucket.clone(), permission: permission.clone(), created: now(), quota_bytes: v["quota_bytes"].as_u64().unwrap_or(0), requests: 0, flagged: false, generation: 1, rotated: 0,
                    label: label.clone(), prefix: prefix.clone(), expires, revoked: false,
                });
                state.save_keys();
                return json(req, 201, serde_json::json!({
                    "token": format!("{}.{}", id, secret), "id": id, "secret": secret, "bucket": bucket, "permission": permission, "flagged": false, "generation": 1,
                    "label": label, "prefix": prefix, "expires": expires, "revoked": false,
                    "note": "secret shown once; use Authorization: Bearer <token> (id.secret) or Bearer <secret>; read keys can also unlock /library/access"
                }));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }
    if seg.len() == 3 && seg[0] == "api" && seg[1] == "keys" && method == Method::Delete {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        state.keys.lock().unwrap().retain(|k| k.id != seg[2]);
        state.save_keys();
        return json(req, 200, serde_json::json!({"deleted": seg[2]}));
    }
    // Revoke: record kept (audit/history), key authenticates nowhere,
    // including live library cookies issued from it.
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "keys" && seg[3] == "revoke" && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let found = {
            let mut keys = state.keys.lock().unwrap();
            match keys.iter_mut().find(|k| k.id == seg[2]) {
                Some(k) => {
                    k.revoked = true;
                    Some(serde_json::json!({"id": k.id, "bucket": k.bucket,
                        "permission": k.permission, "label": k.label,
                        "prefix": k.prefix, "expires": k.expires, "revoked": true}))
                }
                None => None,
            }
        };
        match found {
            Some(v) => { state.save_keys(); return json(req, 200, v); }
            None => return err(req, 404, "key not found"),
        }
    }
    // Flagged-key rotation: only keys flagged as shown/shared/exposed
    // may be rotated. Rotation generates a new secret (generation + 1),
    // invalidates the old one immediately, and clears the flag.
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "keys" && seg[3] == "flag" && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let flagged = v["flagged"].as_bool().unwrap_or(true);
        let found = {
            let mut keys = state.keys.lock().unwrap();
            match keys.iter_mut().find(|k| k.id == seg[2]) {
                Some(k) => { k.flagged = flagged; Some((k.flagged, k.generation.max(1))) }
                None => None,
            }
        };
        match found {
            Some((flagged, generation)) => {
                state.save_keys();
                return json(req, 200, serde_json::json!({"id": seg[2], "flagged": flagged, "generation": generation}));
            }
            None => return err(req, 404, "key not found"),
        }
    }
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "keys" && seg[3] == "rotate" && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let rotated = {
            let mut keys = state.keys.lock().unwrap();
            match keys.iter_mut().find(|k| k.id == seg[2]) {
                Some(k) if k.flagged => {
                    let secret = random_hex(24);
                    k.secret_hash = sha256_hex(secret.as_bytes());
                    k.secret = secret.clone();
                    k.generation = k.generation.max(1) + 1;
                    k.flagged = false;
                    k.rotated = now();
                    Some((secret, k.generation))
                }
                Some(_) => None,
                None => return err(req, 404, "key not found"),
            }
        };
        match rotated {
            Some((secret, generation)) => {
                state.save_keys();
                return json(req, 200, serde_json::json!({
                    "token": format!("{}.{}", seg[2], secret), "id": seg[2], "secret": secret, "generation": generation, "flagged": false,
                    "note": "secret shown once; old secret invalid now; use Authorization: Bearer <token> (id.secret) or Bearer <secret>"
                }));
            }
            None => return err(req, 409, "key is not flagged; only flagged keys can be rotated"),
        }
    }
    // Admin key flag/rotation (same flagged-only rule).
    if seg == ["api", "admin", "key-status"] && method == Method::Get {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let a = state.admin.lock().unwrap();
        return json(req, 200, serde_json::json!({
            "flagged": a.flagged, "generation": a.generation.max(1), "rotated": a.rotated,
            "source": if a.key.is_empty() { "env" } else { "rotated" }
        }));
    }
    if seg == ["api", "admin", "flag-key"] && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let flagged = v["flagged"].as_bool().unwrap_or(true);
        let (flagged, generation) = {
            let mut a = state.admin.lock().unwrap();
            a.flagged = flagged;
            (a.flagged, a.generation.max(1))
        };
        state.save_admin();
        return json(req, 200, serde_json::json!({"flagged": flagged, "generation": generation}));
    }
    if seg == ["api", "admin", "rotate-key"] && method == Method::Post {
        if auth(&state, &req, None) != Perm::Admin { return err(req, 403, "admin required"); }
        let rotated = {
            let mut a = state.admin.lock().unwrap();
            if a.flagged {
                a.key = format!("tb_admin_{}", random_hex(24));
                a.generation = a.generation.max(1) + 1;
                a.flagged = false;
                a.rotated = now();
                Some((a.key.clone(), a.generation))
            } else { None }
        };
        match rotated {
            Some((key, generation)) => {
                state.save_admin();
                return json(req, 200, serde_json::json!({
                    "admin_key": key, "generation": generation, "flagged": false,
                    "note": "admin key shown once; old admin key invalid now"
                }));
            }
            None => return err(req, 409, "admin key is not flagged; only a flagged admin key can be rotated"),
        }
    }

    // Presign
    if seg == ["api", "presign"] && method == Method::Post {
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let m = v["method"].as_str().unwrap_or("GET").to_uppercase();
        let bucket = v["bucket"].as_str().unwrap_or("").to_string();
        let key = v["key"].as_str().unwrap_or("").to_string();
        let ttl = v["expires_in"].as_u64().unwrap_or(3600).min(7 * 24 * 3600);
        if !valid_bucket(&bucket) || key.is_empty() { return err(req, 400, "bucket and key required"); }
        let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
        let allowed = (if m == "GET" || m == "HEAD" { perm.can_read() } else { perm.can_write() })
            && key_prefix_allows(&access_key, &key);
        if !allowed { return err(req, 403, "not allowed to presign this"); }
        // A presigned URL never outlives the key that minted it.
        let mut expires = now() + ttl;
        if let Some(k) = &access_key {
            if k.expires > 0 { expires = expires.min(k.expires); }
        }
        let sig = state.sign(&m, &bucket, &key, expires);
        let url = format!("/api/buckets/{}/objects/{}?expires={}&sig={}",
            bucket, url_encode(&key), expires, sig);
        return json(req, 200, serde_json::json!({"url": url, "method": m, "expires": expires}));
    }

    // Multipart initiate: POST /api/buckets/:b/multipart
    if seg.len() == 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "multipart" && method == Method::Post {
        let bucket = seg[2].clone();
        let body = read_body(&mut req, 65536).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let key = v["key"].as_str().unwrap_or("").to_string();
        if key.is_empty() { return err(req, 400, "key required"); }
        let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
        if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return err(req, 403, "write required"); }
        let upload_id = random_hex(16);
        let dir = state.cfg.data_dir.join("multipart").join(&upload_id);
        let _ = fs::create_dir_all(dir.join("parts"));
        let meta = MultipartMeta {
            bucket, key,
            content_type: v["content_type"].as_str().unwrap_or("application/octet-stream").to_string(),
            created: now(),
        };
        let _ = fs::write(dir.join("meta.json"), serde_json::to_string(&meta).unwrap());
        return json(req, 201, serde_json::json!({"upload_id": upload_id}));
    }
    // Multipart part/complete/abort/list
    if seg.len() >= 3 && seg[0] == "api" && seg[1] == "multipart" {
        let upload_id = seg[2].clone();
        if !upload_id.chars().all(|c| c.is_ascii_hexdigit()) { return err(req, 400, "bad upload_id"); }
        let dir = state.cfg.data_dir.join("multipart").join(&upload_id);
        let meta: Option<MultipartMeta> = fs::read_to_string(dir.join("meta.json")).ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let Some(meta) = meta else { return err(req, 404, "upload not found"); };
        let (perm, access_key) = auth_with_key(&state, &req, Some(&meta.bucket));
        if !perm.can_write() || !key_prefix_allows(&access_key, &meta.key) { return err(req, 403, "write required"); }

        if seg.len() == 5 && seg[3] == "parts" && method == Method::Put {
            let Ok(part) = seg[4].parse::<u32>() else { return err(req, 400, "bad part number"); };
            if part == 0 || part > 10000 { return err(req, 400, "part 1-10000"); }
            let part_path = dir.join("parts").join(part.to_string());
            let tmp = dir.join("parts").join(format!("{}.tmp{}", part, random_hex(4)));
            let mut hasher = Sha256::new(); let mut size = 0u64;
            {
                let mut f = match File::create(&tmp) { Ok(f) => f, Err(e) => return err(req, 500, &e.to_string()) };
                let mut buf = [0u8; 65536];
                loop {
                    match req.as_reader().read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => { hasher.update(&buf[..n]); let _ = f.write_all(&buf[..n]); size += n as u64; }
                        Err(e) => return err(req, 500, &e.to_string()),
                    }
                }
            }
            let _ = fs::rename(&tmp, &part_path);
            return json(req, 200, serde_json::json!({"part": part, "size": size, "etag": hex(&hasher.finalize())}));
        }
        if seg.len() == 4 && seg[3] == "complete" && method == Method::Post {
            let body = read_body(&mut req, 1_000_000).unwrap_or_default();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let mut parts: Vec<u32> = v["parts"].as_array()
                .map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect())
                .unwrap_or_default();
            if parts.is_empty() {
                if let Ok(rd) = fs::read_dir(dir.join("parts")) {
                    parts = rd.flatten().filter_map(|e| e.file_name().to_string_lossy().parse().ok()).collect();
                }
            }
            parts.sort_unstable(); parts.dedup();
            if parts.is_empty() { return err(req, 400, "no parts"); }
            // Stream parts in order into the object store.
            struct PartReader { files: std::collections::VecDeque<File> }
            impl Read for PartReader {
                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    loop {
                        match self.files.front_mut() {
                            None => return Ok(0),
                            Some(f) => {
                                let n = f.read(buf)?;
                                if n == 0 { self.files.pop_front(); } else { return Ok(n); }
                            }
                        }
                    }
                }
            }
            let mut files = std::collections::VecDeque::new();
            for p in &parts {
                match File::open(dir.join("parts").join(p.to_string())) {
                    Ok(f) => files.push_back(f),
                    Err(_) => return err(req, 400, &format!("missing part {}", p)),
                }
            }
            let mut reader = PartReader { files };
            match store_stream(&state, &meta.bucket, &meta.key, &meta.content_type, &mut reader) {
                Ok(m) => {
                    let _ = fs::remove_dir_all(&dir);
                    return json(req, 201, serde_json::json!({"key": m.key, "size": m.size, "etag": m.etag, "version_id": m.version_id}));
                }
                Err(e) => return err(req, 500, &e.to_string()),
            }
        }
        if seg.len() == 3 && method == Method::Delete {
            let _ = fs::remove_dir_all(&dir);
            return json(req, 200, serde_json::json!({"aborted": upload_id}));
        }
        if seg.len() == 3 && method == Method::Get {
            let mut parts = Vec::new();
            if let Ok(rd) = fs::read_dir(dir.join("parts")) {
                for e in rd.flatten() {
                    if let Ok(n) = e.file_name().to_string_lossy().parse::<u32>() {
                        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                        parts.push(serde_json::json!({"part": n, "size": size}));
                    }
                }
            }
            parts.sort_by_key(|p| p["part"].as_u64().unwrap_or(0));
            return json(req, 200, serde_json::json!({
                "upload_id": upload_id, "bucket": meta.bucket, "key": meta.key, "parts": parts
            }));
        }
        return err(req, 405, "method not allowed");
    }

    // Objects: /api/buckets/:b/objects[/<key...>]
    if seg.len() >= 4 && seg[0] == "api" && seg[1] == "buckets" && seg[3] == "objects" {
        let bucket = seg[2].clone();
        if !valid_bucket(&bucket) { return err(req, 400, "invalid bucket"); }
        if seg.len() == 4 {
            if method != Method::Get { return err(req, 405, "method not allowed"); }
            let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
            if !perm.can_read() { return err(req, 403, "read required"); }
            let prefix = query.get("prefix").cloned().unwrap_or_default();
            // Parent-dir listing is allowed; results stay inside the
            // key's prefix.
            let objs = filter_key_prefix(state.list_objects(&bucket, &prefix), &access_key, |o| &o.key);
            return json(req, 200, serde_json::json!({"bucket": bucket, "objects": objs}));
        }
        let key = seg[4..].join("/");
        if key.is_empty() || key.contains("..") { return err(req, 400, "invalid key"); }
        let method_str = format!("{:?}", method).to_uppercase();
        match method {
            Method::Put => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                let allowed = (perm.can_write() && key_prefix_allows(&access_key, &key))
                    || presigned_ok(&state, "PUT", &bucket, &key, &query);
                if !allowed { return err(req, 403, "write required"); }
                if !state.bucket_dir(&bucket).is_dir() { return err(req, 404, "bucket not found"); }
                let incoming: u64 = header(&req, "Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
                if quota_exceeded(&state, &bucket, &req, &query, incoming) { return err(req, 413, "per-key quota exceeded"); }
                let ct = header(&req, "Content-Type").unwrap_or_else(|| "application/octet-stream".into());
                // Take reader out via a wrapper: tiny_http Request implements Read through as_reader.
                struct ReqReader<'a>(&'a mut Request);
                impl Read for ReqReader<'_> {
                    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                        self.0.as_reader().read(buf)
                    }
                }
                let mut reader = ReqReader(&mut req);
                match store_stream(&state, &bucket, &key, &ct, &mut reader) {
                    Ok(m) => return json(req, 201, serde_json::json!({"key": m.key, "size": m.size, "etag": m.etag, "version_id": m.version_id})),
                    Err(e) => return err(req, 500, &e.to_string()),
                }
            }
            Method::Get | Method::Head => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                let allowed = (perm.can_read() && key_prefix_allows(&access_key, &key))
                    || public_allowed(&state, &bucket, &key)
                    || library_cookie_allows(&state, &req, &bucket, &key)
                    || presigned_ok(&state, &method_str, &bucket, &key, &query)
                    || presigned_ok(&state, "GET", &bucket, &key, &query);
                if !allowed { return err(req, 403, "read required"); }
                let version = query.get("versionId").map(|v| v.as_str());
                let Some(meta) = state.latest_meta(&bucket, &key, version) else {
                    return err(req, 404, "object not found");
                };
                if meta.delete_marker && version.is_none() { return err(req, 404, "object not found (delete marker)"); }
                let mut file = match object_reader(&state, &bucket, &meta) {
                    Ok(f) => f, Err(_) => return err(req, 404, "object data missing"),
                };
                let range = header(&req, "Range").and_then(|h| parse_range(&h, meta.size));
                let (start, end, status) = match range {
                    Some((s, e)) => (s, e, 206),
                    None => (0, meta.size.saturating_sub(1), 200),
                };
                let len = if meta.size == 0 { 0 } else { end - start + 1 };
                if start > 0 { let _ = io::copy(&mut file.by_ref().take(start), &mut io::sink()); }
                let reader: Box<dyn Read + Send> = if method == Method::Head {
                    Box::new(io::empty())
                } else {
                    Box::new(file.take(len))
                };
                let mut resp = Response::new(StatusCode(status), cors_headers(&req), reader, Some(len as usize), None)
                    .with_chunked_threshold(usize::MAX);
                resp.add_header(Header::from_bytes(&b"Content-Type"[..], meta.content_type.as_bytes()).unwrap());
                resp.add_header(Header::from_bytes(&b"ETag"[..], format!("\"{}\"", meta.etag).as_bytes()).unwrap());
                resp.add_header(Header::from_bytes(&b"Accept-Ranges"[..], &b"bytes"[..]).unwrap());
                resp.add_header(Header::from_bytes(&b"x-amz-version-id"[..], meta.version_id.as_bytes()).unwrap());
            if !meta.cache_control.is_empty() {
                resp.add_header(Header::from_bytes(&b"Cache-Control"[..], meta.cache_control.as_bytes()).unwrap());
            } else if state.bucket_config(&bucket).public_read {
                resp.add_header(Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=300"[..]).unwrap());
            }
                if status == 206 {
                    resp.add_header(Header::from_bytes(&b"Content-Range"[..],
                        format!("bytes {}-{}/{}", start, end, meta.size).as_bytes()).unwrap());
                }
                let _ = req.respond(resp);
                return;
            }
            Method::Delete => {
                let (perm, access_key) = auth_with_key(&state, &req, Some(&bucket));
                if !perm.can_write() || !key_prefix_allows(&access_key, &key) { return err(req, 403, "write required"); }
                if let Some(m) = state.latest_meta(&bucket, &key, query.get("versionId").map(|v| v.as_str())) {
                    if is_locked(&m) { return err(req, 403, "object locked (retention/legal hold)"); }
                }
                notify_webhook(&state, "object.deleted", &bucket, &key, "", 0);
                if let Some(version) = query.get("versionId") {
                    let (data_path, meta_path) = state.object_paths(&bucket, &key, version);
                    let existed = meta_path.exists();
                    let _ = fs::remove_file(&data_path);
                    let _ = fs::remove_file(&meta_path);
                    return json(req, 200, serde_json::json!({"deleted": key, "version_id": version, "existed": existed}));
                }
                if state.bucket_config(&bucket).versioning {
                    // Delete marker: current version hidden, history kept.
                    let version_id = random_hex(12);
                    let (_d, meta_path) = state.object_paths(&bucket, &key, &version_id);
                    let _ = fs::create_dir_all(state.objects_dir(&bucket));
                    let seq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
                    let marker = ObjectMeta { key: key.clone(), size: 0, etag: String::new(),
                        content_type: String::new(), modified: now(), version_id: version_id.clone(),
                        seq, delete_marker: true, cache_control: String::new(), metadata: HashMap::new(), tags: HashMap::new(), deduped: false, encoding: String::new(), stored_size: 0, retain_until: 0, legal_hold: false, tier: String::new() };
                    let _ = fs::write(&meta_path, serde_json::to_string(&marker).unwrap());
                    return json(req, 200, serde_json::json!({"deleted": key, "delete_marker": true, "version_id": version_id}));
                }
                let (data_path, meta_path) = state.object_paths(&bucket, &key, "null");
                let existed = meta_path.exists();
                let _ = fs::remove_file(&data_path);
                let _ = fs::remove_file(&meta_path);
                return json(req, 200, serde_json::json!({"deleted": key, "existed": existed}));
            }
            _ => return err(req, 405, "method not allowed"),
        }
    }

    err(req, 404, "not found")
}

fn load_config() -> Config {
    let data_dir = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "./data".into()));
    let _ = fs::create_dir_all(data_dir.join("buckets"));
    let _ = fs::create_dir_all(data_dir.join("multipart"));
    let secret_path = data_dir.join("signing_secret");
    let signing_secret = if let Ok(s) = std::env::var("SIGNING_SECRET") {
        s.into_bytes()
    } else if let Ok(s) = fs::read_to_string(&secret_path) {
        s.trim().as_bytes().to_vec()
    } else {
        let s = random_hex(32);
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut f) = opts.open(&secret_path) { let _ = f.write_all(s.as_bytes()); }
        s.into_bytes()
    };
    Config {
        addr: std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:8420".into()),
        data_dir,
        admin_key: std::env::var("ADMIN_KEY").unwrap_or_default(),
        signing_secret,
        public_host: std::env::var("PUBLIC_HOST").unwrap_or_else(|_| "bucket.pgwiz.cloud".into()),
    }
}

fn main() {
    let cfg = load_config();
    if cfg.admin_key.is_empty()
        && !cfg.data_dir.join("admin-key.json").exists() {
        eprintln!("WARNING: ADMIN_KEY not set — admin endpoints disabled");
    }
    let keys: Vec<AccessKey> = fs::read_to_string(cfg.data_dir.join("keys.json")).ok()
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let admin: AdminKeyState = fs::read_to_string(cfg.data_dir.join("admin-key.json")).ok()
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let state = Arc::new(State { cfg: cfg.clone(), keys: Mutex::new(keys), admin: Mutex::new(admin), started: now(), access_failures: Mutex::new(HashMap::new()) });
    let server = Server::http(&cfg.addr).expect("bind failed");
    println!("tinybucket {} listening on {} data={}", VERSION, cfg.addr, cfg.data_dir.display());
    let server = Arc::new(server);
    // Small fixed thread pool: predictable RAM.
    let workers: usize = std::env::var("WORKERS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    let mut handles = Vec::new();
    for _ in 0..workers {
        let server = server.clone();
        let state = state.clone();
        handles.push(std::thread::spawn(move || {
            for req in server.incoming_requests() {
                handle(state.clone(), req);
            }
        }));
    }
    for h in handles { let _ = h.join(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bucket_names() {
        assert!(valid_bucket("backups-2026"));
        assert!(!valid_bucket("Bad_Name"));
        assert!(!valid_bucket("ab"));
        assert!(!valid_bucket("-abc"));
    }
    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=0-9999", 1000), Some((0, 999)));
    }
    #[test]
    fn url_codec() {
        assert_eq!(url_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(url_encode("a b/c"), "a%20b/c");
    }
    #[test]
    fn vhost() {
        assert_eq!(vhost_bucket("backups.bucket.pgwiz.cloud", "bucket.pgwiz.cloud").as_deref(), Some("backups"));
        assert_eq!(vhost_bucket("bucket.pgwiz.cloud", "bucket.pgwiz.cloud"), None);
        assert_eq!(vhost_bucket("a.b.bucket.pgwiz.cloud:443", "bucket.pgwiz.cloud"), None);
    }
    #[test]
    fn flagged_rotation_defaults() {
        // Old keys.json rows (no flagged/generation) load unflagged, gen 1:
        // rotation stays blocked until a key is explicitly flagged.
        let k: AccessKey = serde_json::from_str(
            r#"{"id":"tb_x","secret_hash":"h","bucket":"b","permission":"read","created":1}"#).unwrap();
        assert!(!k.flagged);
        assert_eq!(k.generation, 1);
        let a = AdminKeyState::default();
        assert!(!a.flagged && a.generation == 1 && a.key.is_empty());
    }
    #[test]
    fn library_version_and_platform() {
        assert_eq!(detect_version("mobile/dukani-pos-2.0.28.apk").as_deref(), Some("2.0.28"));
        assert_eq!(detect_version("desktop/Dukani POS_2.0.26_x64-setup.exe").as_deref(), Some("2.0.26"));
        assert_eq!(detect_version("mobile/dukani-pos-latest.apk"), None);
        assert!(version_key("2.0.28") > version_key("2.0.9"));
        assert_eq!(platform_for("mobile/dukani-pos-2.0.28.apk"), "Android");
        assert_eq!(platform_for("desktop/Dukani POS_2.0.28_x64-setup.exe"), "Windows");
        assert_eq!(platform_for("desktop/linux/dukani-pos-latest.deb"), "Linux");
        assert_eq!(platform_for("desktop/macos/dukani-pos-latest.dmg"), "macOS");
        assert_eq!(encode_path("desktop/Dukani POS_2.0.28_x64-setup.exe"),
            "desktop/Dukani%20POS_2.0.28_x64-setup.exe");
        assert_eq!(file_kind("mobile/dukani-pos-2.0.28.apk"), "Android app");
        assert_eq!(file_kind("mobile/version.json"), "Update manifest");
        assert!(platform_icon("Android").contains("<svg"));
    }
    #[test]
    fn library_header_branding() {
        let page = library_page("TinyBucket Library", "sub", &[], "");
        assert!(page.contains(LIBRARY_LOGO_SVG));
        assert!(!page.contains(">TB<"));
        assert!(!page.contains("<a href=\"/dukani\">Dukani POS</a>"));
    }
    #[test]
    fn new_bucket_config_defaults_private() {
        let cfg = BucketConfig::default();
        assert!(!cfg.public_read && cfg.public_prefixes.is_empty());
        let src = include_str!("main.rs");
        assert!(src.contains("state.ensure_bucket_config(&name)"));
        assert!(src.contains("library_visible"));
    }
    #[test]
    fn bucket_list_reports_visibility() {
        // Guard: admin list carries visibility so private/partly-public
        // buckets (e.g. wolan) are explainable in the console, not missing.
        let src = include_str!("main.rs");
        assert!(src.contains("\"visibility\": visibility"));
        assert!(src.contains("\"public_prefixes\": cfg.public_prefixes,\n                        \"library_visible\""));
        assert!(src.contains("\"config_present\""));
    }
    #[test]
    fn scoped_key_defaults_and_rules() {
        // Old keys.json rows load unscoped, never-expiring, unrevoked.
        let old: AccessKey = serde_json::from_str(
            r#"{"id":"tb_x","secret_hash":"h","bucket":"b","permission":"read","created":1}"#).unwrap();
        assert_eq!(old.label, "");
        assert_eq!(old.prefix, "");
        assert_eq!(old.expires, 0);
        assert!(!old.revoked);
        assert!(old.is_active_at(u64::MAX - 1));
        assert!(old.allows_object("anything/at/all.txt"));

        let mut k = old.clone();
        k.prefix = "private/".to_string();
        assert!(k.allows_object("private/secret.txt"));
        assert!(!k.allows_object("other/secret.txt"));
        assert!(!k.allows_object("private2/secret.txt"));

        k.expires = 1_000;
        assert!(k.is_active_at(999));
        assert!(!k.is_active_at(1_000));
        assert!(!k.is_active_at(1_001));
        k.expires = 0;
        k.revoked = true;
        assert!(!k.is_active_at(1));

        assert!(valid_key_prefix(""));
        assert!(valid_key_prefix("private/"));
        assert!(!valid_key_prefix("/private/"));
        assert!(!valid_key_prefix("../private/"));
        assert!(!valid_key_prefix("private/../other/"));
    }
    #[test]
    fn library_cookie_sign_verify() {
        let secret = b"test-signing-secret";
        let exp = library_cookie_exp(0, 1_000);
        assert_eq!(exp, 1_000 + 12 * 3600);
        // Cookie never outlives the key.
        assert_eq!(library_cookie_exp(2_000, 1_000), 2_000);

        let value = library_cookie_value(secret, "tb_abc", exp);
        assert_eq!(verify_library_cookie(secret, &value, 1_000),
            Some(("tb_abc".to_string(), exp)));
        // Expired, tampered and wrong-secret cookies all fail.
        assert_eq!(verify_library_cookie(secret, &value, exp), None);
        let tampered = format!("{}0", &value[..value.len() - 1]);
        assert_eq!(verify_library_cookie(secret, &tampered, 1_000), None);
        assert_eq!(verify_library_cookie(b"other-secret", &value, 1_000), None);
        assert_eq!(verify_library_cookie(secret, "garbage", 1_000), None);
        assert_eq!(verify_library_cookie(secret, "", 1_000), None);
    }
    #[test]
    fn library_access_nav_and_form() {
        let page = library_page("TinyBucket Library", "sub", &[], "");
        assert!(page.contains("<a href=\"/library/access\">Private access</a>"));
        let src = include_str!("main.rs");
        assert!(src.contains("name=\\\"key\\\" type=\\\"password\\\""));
        assert!(src.contains("HttpOnly; Secure; SameSite=Lax"));
    }
    #[test]
    fn library_access_rate_limit() {
        // 4 failures: still allowed. 5th inside window: locked until the
        // oldest leaves the 15-minute window.
        let f = vec![100, 200, 300, 400];
        assert_eq!(access_retry_after(&f, 500, 5, 900), None);
        let f = vec![100, 200, 300, 400, 500];
        assert_eq!(access_retry_after(&f, 500, 5, 900), Some(500));
        assert_eq!(access_retry_after(&f, 999, 5, 900), Some(1));
        assert_eq!(access_retry_after(&f, 1000, 5, 900), None);
        // Old failures outside the window never lock.
        assert_eq!(access_retry_after(&[1, 2, 3, 4, 5], 10_000, 5, 900), None);
        // Client identity: X-Real-IP trusted only from loopback proxy.
        let lo: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let ext: std::net::IpAddr = "203.0.113.9".parse().unwrap();
        assert_eq!(access_client_ip(Some(lo), Some("198.51.100.7"), None), "198.51.100.7");
        assert_eq!(access_client_ip(Some(ext), Some("198.51.100.7"), None), "203.0.113.9");
        assert_eq!(access_client_ip(Some(lo), Some("not-an-ip"), None), "127.0.0.1");
        assert_eq!(access_client_ip(None, Some("198.51.100.7"), None), "unknown");
        // Behind Cloudflare: edge peer + CF-Connecting-IP = real client;
        // spoofed CF header from a non-Cloudflare peer is ignored.
        assert_eq!(access_client_ip(Some(lo), Some("104.16.0.5"),
            Some("198.51.100.7")), "198.51.100.7");
        assert_eq!(access_client_ip(Some(lo), Some("198.51.100.9"),
            Some("203.0.113.55")), "198.51.100.9");
        assert!(is_cloudflare_ip("104.16.0.5".parse().unwrap()));
        assert!(!is_cloudflare_ip("198.51.100.7".parse().unwrap()));
    }
    #[test]
    fn hash_known() {
        assert_eq!(sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
