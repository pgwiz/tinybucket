import anime from 'animejs';
import './style.css';
import './panels.css';

interface Bucket { name: string; objects: number; bytes: number; versioning?: boolean; public_read?: boolean }
interface Obj {
  key: string; size: number; etag: string; content_type: string; modified: number;
  version_id?: string; deduped?: boolean; encoding?: string; stored_size?: number;
  retain_until?: number; legal_hold?: boolean; tier?: string;
}
interface AccessKey { id: string; bucket: string; permission: string; created: number; quota_bytes?: number; requests?: number; flagged?: boolean; generation?: number; rotated?: number }
interface Snapshot { id: string; name: string; created: number; total_bytes: number; objects: number }
interface AuditEntry { ts: number; method: string; path: string; key_id: string; remote: string }

const TIERS = ['local', 'drive', 'dropbox', 'photos', 'telegram', 'mega'];
const DEFAULT_ENDPOINT = 'https://bucket.pgwiz.cloud';

const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
const store = {
  get endpoint() { return localStorage.getItem('tb_endpoint') || ''; },
  set endpoint(v: string) { localStorage.setItem('tb_endpoint', v.replace(/\/$/, '')); },
  get admin() { return localStorage.getItem('tb_admin') || ''; },
  set admin(v: string) { localStorage.setItem('tb_admin', v); },
};

async function api<T = any>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await fetch(store.endpoint + path, {
    ...init,
    headers: {
      'Content-Type': 'application/json',
      ...(store.admin ? { Authorization: `Bearer ${store.admin}` } : {}),
      ...(init.headers || {}),
    },
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data as T;
}
const fmtBytes = (n: number) =>
  n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB`
  : n < 1073741824 ? `${(n / 1048576).toFixed(1)} MB` : `${(n / 1073741824).toFixed(2)} GB`;
const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
const when = (ts: number) => ts ? new Date(ts * 1000).toLocaleString() : '–';
const pct = (used: number, total: number) => total > 0 ? Math.min(100, Math.round((used / total) * 100)) : 0;

let buckets: Bucket[] = [];
let currentBucket = '';
let compressionOn = false;

document.querySelector('#app')!.innerHTML = `
<header>
  <div class="brand">
    <svg class="bucket-svg" viewBox="0 0 64 64" aria-hidden="true">
      <path class="bucket-body" d="M10 18 L54 18 L49 56 Q48 60 44 60 L20 60 Q16 60 15 56 Z"/>
      <path class="bucket-rim" d="M8 14 Q32 6 56 14 Q32 22 8 14Z"/>
      <circle class="drop" cx="32" cy="38" r="5"/>
    </svg>
    <div><h1>TinyBucket</h1><p>Custom backup storage · Rust binary · ~3 MB RAM · v0.2.4</p></div>
  </div>
  <div class="health"><span id="dot"></span><span id="health-text">not connected</span></div>
  <a class="primary-btn" href="/api-docs.html">API docs</a>
</header>

<section class="card connect">
  <h2>Connect</h2>
  <div class="row">
    <input id="endpoint" placeholder="https://bucket.pgwiz.cloud  (backend endpoint)" />
    <input id="admin" type="password" placeholder="Admin key" />
    <button id="connect" class="primary">Connect</button>
  </div>
  <p class="hint">Endpoint + admin key stay in this browser only. Backend is the precompiled Rust binary on your VPS.</p>
  <div class="row" id="admin-key-row">
    <span class="meta" id="admin-key-status">Admin key: connect to check flag/generation.</span>
    <button id="flag-admin-key">Flag admin key</button>
    <button id="rotate-admin-key" class="danger" disabled>Rotate flagged admin key</button>
  </div>
  <p class="hint">Flag a key that was shown or shared; only flagged keys can be rotated. Rotation generates a new secret and kills the old one immediately.</p>
  <div class="stats">
    <div><b id="st-buckets">–</b><span>buckets</span></div>
    <div><b id="st-objects">–</b><span>objects</span></div>
    <div><b id="st-bytes">–</b><span>stored</span></div>
    <div><b id="st-saved">–</b><span>saved by dedup</span></div>
    <div><b id="st-rss">–</b><span>backend RAM</span></div>
  </div>
</section>

<main>
  <section class="card">
    <div class="card-head"><h2>Public library</h2></div>
    <p class="hint">Visually browse public buckets like a library — folders, versions and platforms, no login. Private buckets never appear.</p>
    <div class="row">
      <a class="primary-btn" id="open-library" href="https://bucket.pgwiz.cloud/library" target="_blank" rel="noopener">Open library</a>
      <a class="primary-btn" id="open-dukani-library" href="https://dukani-pos-ota.bucket.pgwiz.cloud/" target="_blank" rel="noopener">Dukani public bucket</a>
    </div>
    <p class="hint mono" id="library-urls">https://dukani-pos-ota.bucket.pgwiz.cloud/ · /library · /dukani</p>
  </section>

  <section class="card">
    <div class="card-head"><h2>Buckets</h2>
      <form id="new-bucket" class="inline"><input name="name" placeholder="new-bucket" required pattern="[a-z0-9-]{3,63}"/><button class="primary">Create</button></form>
    </div>
    <div id="bucket-list" class="list"><p class="empty">Connect to load buckets.</p></div>
  </section>

  <section class="card">
    <div class="card-head"><h2 id="objects-title">Objects</h2>
      <label class="upload primary-btn">Upload<input id="upload" type="file" hidden /></label>
    </div>
    <div class="row" style="margin-top:10px">
      <button id="toggle-versioning">Toggle versioning</button>
      <button id="toggle-public">Toggle public read</button>
      <button id="show-versions">Versions</button>
    </div>
    <div id="version-list" class="list"></div>
    <div id="progress" class="progress" hidden><div id="progress-bar"></div><span id="progress-text"></span></div>
    <div id="object-list" class="list"><p class="empty">Pick a bucket.</p></div>
  </section>

  <section class="card">
    <div class="card-head"><h2 id="settings-title">Bucket settings</h2></div>
    <div class="kv">
      <span>Compression (gzip)</span>
      <button id="toggle-compression">–</button>
    </div>
    <form id="lock-form" class="kv">
      <label for="lock-days">Object lock (retention days, 0 = off)</label>
      <span class="inline"><input id="lock-days" type="number" min="0" step="1" placeholder="0" /><button>Save</button></span>
    </form>
    <form id="webhook-form" class="kv">
      <label for="webhook-url">Webhook URL (put/delete, HMAC-signed)</label>
      <span class="inline grow"><input id="webhook-url" type="url" placeholder="https://example.com/hook (empty = off)" /><button>Save</button></span>
    </form>
    <div class="kv">
      <label for="placement">Placement tier</label>
      <select id="placement">${TIERS.map((t) => `<option>${t}</option>`).join('')}</select>
    </div>
    <form id="tiering-form" class="kv">
      <label for="tier-policy">Tiering policy</label>
      <span class="inline grow"><input id="tier-policy" placeholder="warm:30:drive,cold:90:telegram" /><button>Save</button></span>
    </form>
    <p class="hint">Policy format: stage:age-days:tier, comma separated. Planner only — move bytes with the tier scripts, then objects show their tier.</p>
    <div id="tier-candidates" class="list"></div>
  </section>

  <section class="card">
    <div class="card-head"><h2 id="snapshots-title">Snapshots</h2>
      <form id="new-snapshot" class="inline">
        <input name="name" placeholder="name (optional)" />
        <input name="prefix" placeholder="prefix (optional)" />
        <button class="primary">Take snapshot</button>
      </form>
    </div>
    <p class="hint">Named restore points: a manifest of keys, sizes, etags and versions at this moment.</p>
    <div id="snapshot-list" class="list"><p class="empty">Connect to load snapshots.</p></div>
    <div id="snapshot-detail" class="list"></div>
  </section>

  <section class="card">
    <div class="card-head"><h2>Access keys &amp; quotas</h2>
      <form id="new-key" class="inline">
        <select name="permission"><option>readwrite</option><option>read</option><option>write</option></select>
        <input name="quota_mb" type="number" min="0" step="1" placeholder="quota MB (0 = none)" />
        <button class="primary">Create for bucket</button>
      </form>
    </div>
    <div id="key-list" class="list"><p class="empty">Scoped per bucket. Secret shown once.</p></div>
  </section>

  <section class="card">
    <div class="card-head"><h2>Usage</h2><button id="refresh-usage">Refresh</button></div>
    <div id="usage-list" class="list"><p class="empty">Per-bucket bytes and per-key quota/requests.</p></div>
  </section>

  <section class="card">
    <div class="card-head"><h2>Storage tiers</h2><button id="refresh-tiers">Refresh</button></div>
    <p class="hint">External tiers hold encrypted blobs only; credentials stay in client-side env, never on the server. MEGA is research-only (no official API).</p>
    <div id="tier-list" class="list"><p class="empty">Connect to load tier health.</p></div>
    <div id="tier-buckets" class="list"></div>
  </section>

  <section class="card">
    <div class="card-head"><h2>Dedup &amp; integrity</h2>
      <span class="inline"><button id="refresh-dedup">Refresh</button><button id="run-scrub">Run scrub</button></span>
    </div>
    <div id="dedup-stats" class="list"><p class="empty">Content-hash dedup across buckets.</p></div>
    <div id="scrub-result" class="list"></div>
  </section>

  <section class="card wide">
    <div class="card-head"><h2>Audit log</h2>
      <span class="inline">
        <select id="audit-tail"><option>50</option><option selected>100</option><option>500</option></select>
        <button id="refresh-audit">Refresh</button>
      </span>
    </div>
    <div id="audit-list" class="audit"><p class="empty">Append-only request log (admin).</p></div>
  </section>
</main>
<div id="toast"></div>
<footer>Buckets · scoped keys + quotas · versioning · snapshots · dedup · compression · object lock · webhooks · tiers · audit — one Rust binary, filesystem storage.</footer>`;

function toast(msg: string, bad = false) {
  const t = $('#toast');
  t.textContent = msg;
  t.className = bad ? 'show bad' : 'show';
  anime({ targets: t, translateY: [16, 0], opacity: [0, 1], duration: 350, easing: 'easeOutCubic' });
  setTimeout(() => t.classList.remove('show'), 4200);
}
function animateIn(sel: string) {
  anime({ targets: sel, translateY: [14, 0], opacity: [0, 1], delay: anime.stagger(60), duration: 500, easing: 'easeOutCubic' });
}
function countUp(el: HTMLElement, value: number, format: (n: number) => string) {
  const obj = { v: 0 };
  anime({ targets: obj, v: value, duration: 800, easing: 'easeOutCubic',
    update: () => { el.textContent = format(Math.round(obj.v)); } });
}
function panelError(sel: string, e: unknown) {
  $(sel).innerHTML = `<p class="empty">${esc((e as Error).message || String(e))}</p>`;
}

async function refresh() {
  const health = await api('/healthz');
  $('#dot').className = 'on';
  $('#health-text').textContent = `v${health.version} · up ${health.uptime_s}s`;
  const stats = await api('/api/stats');
  countUp($('#st-buckets'), stats.buckets, String);
  countUp($('#st-objects'), stats.objects, String);
  countUp($('#st-bytes'), stats.bytes, fmtBytes);
  $('#st-rss').textContent = `${(stats.rss_kb / 1024).toFixed(1)} MB`;
  buckets = (await api('/api/buckets')).buckets;
  if (!currentBucket && buckets.length) currentBucket = buckets[0].name;
  if (currentBucket && !buckets.some((b) => b.name === currentBucket)) currentBucket = buckets[0]?.name || '';
  renderBuckets();
  await Promise.allSettled([
    renderObjects(), renderKeys(), renderAdminKeyStatus(), renderBucketSettings(), renderSnapshots(),
    renderUsage(), renderTiers(), renderDedup(), renderAudit(),
  ]);
}
function renderBuckets() {
  $('#bucket-list').innerHTML = buckets.length ? buckets.map((b) => `
    <button class="item bucket ${b.name === currentBucket ? 'active' : ''}" data-bucket="${esc(b.name)}">
      <span class="name">${esc(b.name)}</span>
      <span class="meta">${b.objects} objects · ${fmtBytes(b.bytes)}${b.versioning ? ' · versioning on' : ''}${b.public_read ? ' · public read' : ''}</span>
    </button>`).join('') : '<p class="empty">No buckets yet. Create one above.</p>';
  document.querySelectorAll('[data-bucket]').forEach((el) =>
    el.addEventListener('click', async () => {
      currentBucket = (el as HTMLElement).dataset.bucket!;
      renderBuckets();
      await Promise.allSettled([renderObjects(), renderBucketSettings(), renderSnapshots()]);
    }));
  animateIn('#bucket-list .item');
}

function objBadges(o: Obj): string {
  const badges: string[] = [];
  if (o.tier && o.tier !== 'local') badges.push(`<span class="badge tier">${esc(o.tier)}</span>`);
  if (o.encoding) badges.push(`<span class="badge">${esc(o.encoding)}${o.stored_size ? ` · stored ${fmtBytes(o.stored_size)}` : ''}</span>`);
  if (o.deduped) badges.push('<span class="badge">deduped</span>');
  if (o.legal_hold) badges.push('<span class="badge lock">legal hold</span>');
  else if (o.retain_until && o.retain_until * 1000 > Date.now())
    badges.push(`<span class="badge lock">locked until ${esc(new Date(o.retain_until * 1000).toLocaleDateString())}</span>`);
  return badges.join(' ');
}
async function renderObjects() {
  $('#objects-title').textContent = currentBucket ? `Objects — ${currentBucket}` : 'Objects';
  if (!currentBucket) { $('#object-list').innerHTML = '<p class="empty">Pick a bucket.</p>'; return; }
  const { objects } = await api<{ objects: Obj[] }>(`/api/buckets/${currentBucket}/objects`);
  $('#object-list').innerHTML = objects.length ? objects.map((o) => `
    <div class="item">
      <span class="name">${esc(o.key)}</span> ${objBadges(o)}
      <span class="meta">${fmtBytes(o.size)} · ${when(o.modified)}</span>
      <span class="actions">
        <button data-dl="${esc(o.key)}">Download link</button>
        <button data-hold="${esc(o.key)}" data-on="${o.legal_hold ? '1' : ''}">${o.legal_hold ? 'Release hold' : 'Legal hold'}</button>
        <button data-del="${esc(o.key)}" class="danger">Delete</button>
      </span>
    </div>`).join('') : '<p class="empty">Empty bucket. Upload a backup.</p>';
  document.querySelectorAll('[data-dl]').forEach((el) => el.addEventListener('click', async () => {
    const key = (el as HTMLElement).dataset.dl!;
    const p = await api('/api/presign', { method: 'POST',
      body: JSON.stringify({ method: 'GET', bucket: currentBucket, key, expires_in: 3600 }) });
    await navigator.clipboard.writeText(store.endpoint + p.url).catch(() => {});
    toast('Presigned link copied (1 hour)');
  }));
  document.querySelectorAll('[data-hold]').forEach((el) => el.addEventListener('click', async () => {
    const d = (el as HTMLElement).dataset;
    try {
      await api(`/api/buckets/${currentBucket}/legal-hold`, { method: 'POST',
        body: JSON.stringify({ key: d.hold, hold: !d.on }) });
      toast(d.on ? 'Legal hold released' : 'Legal hold set');
      await renderObjects();
    } catch (e) { toast((e as Error).message, true); }
  }));
  document.querySelectorAll('[data-del]').forEach((el) => el.addEventListener('click', async () => {
    const key = (el as HTMLElement).dataset.del!;
    if (!confirm(`Delete ${key}?`)) return;
    try {
      await api(`/api/buckets/${currentBucket}/objects/${key.split('/').map(encodeURIComponent).join('/')}`, { method: 'DELETE' });
      toast('Deleted'); await refresh();
    } catch (e) { toast((e as Error).message, true); }
  }));
  animateIn('#object-list .item');
}

async function renderBucketSettings() {
  $('#settings-title').textContent = currentBucket ? `Bucket settings — ${currentBucket}` : 'Bucket settings';
  if (!currentBucket) return;
  try {
    const [comp, lock, hook, place, tiering] = await Promise.all([
      api(`/api/buckets/${currentBucket}/compression`),
      api(`/api/buckets/${currentBucket}/object-lock`),
      api(`/api/buckets/${currentBucket}/webhook`),
      api(`/api/buckets/${currentBucket}/placement`),
      api(`/api/buckets/${currentBucket}/tiering`),
    ]);
    compressionOn = !!comp.compression;
    $('#toggle-compression').textContent = compressionOn ? 'On — turn off' : 'Off — turn on';
    ($('#lock-days') as HTMLInputElement).value = String(lock.lock_days || 0);
    ($('#webhook-url') as HTMLInputElement).value = hook.webhook_url || '';
    ($('#placement') as HTMLSelectElement).value = place.placement || 'local';
    ($('#tier-policy') as HTMLInputElement).value = tiering.policy || '';
    const cand: any[] = tiering.candidates || [];
    $('#tier-candidates').innerHTML = cand.length
      ? `<p class="hint">${cand.length} object(s) due to move:</p>` + cand.slice(0, 20).map((c) => `
        <div class="item"><span class="name">${esc(c.key)}</span>
        <span class="meta">${fmtBytes(c.size)} · ${c.age_days}d old · ${esc(c.from_tier)} → ${esc(c.to_tier)} (${esc(c.stage)})</span></div>`).join('')
      : '<p class="empty">No objects due to move under this policy.</p>';
  } catch (e) { panelError('#tier-candidates', e); }
}

async function renderSnapshots() {
  $('#snapshots-title').textContent = currentBucket ? `Snapshots — ${currentBucket}` : 'Snapshots';
  if (!currentBucket) { $('#snapshot-list').innerHTML = '<p class="empty">Pick a bucket.</p>'; return; }
  try {
    const { snapshots } = await api<{ snapshots: Snapshot[] }>(`/api/buckets/${currentBucket}/snapshots`);
    $('#snapshot-list').innerHTML = snapshots.length ? [...snapshots].reverse().map((s) => `
      <div class="item"><span class="name">${esc(s.name || s.id)}</span>
        <span class="meta">${s.objects} objects · ${fmtBytes(s.total_bytes)} · ${when(s.created)}</span>
        <span class="actions">
          <button data-snap-view="${esc(s.id)}">View</button>
          <button data-snap-del="${esc(s.id)}" class="danger">Delete</button>
        </span></div>`).join('') : '<p class="empty">No snapshots yet.</p>';
    document.querySelectorAll('[data-snap-view]').forEach((el) => el.addEventListener('click', async () => {
      const id = (el as HTMLElement).dataset.snapView!;
      const m = await api(`/api/buckets/${currentBucket}/snapshots/${id}`);
      $('#snapshot-detail').innerHTML = `<p class="hint">Snapshot ${esc(m.name || m.id)} — ${m.objects.length} objects, ${fmtBytes(m.total_bytes)}</p>`
        + m.objects.slice(0, 50).map((o: any) => `
          <div class="item"><span class="name">${esc(o.key)}</span>
          <span class="meta">${fmtBytes(o.size)} · <span class="mono">${esc(String(o.etag).slice(0, 12))}…</span></span></div>`).join('');
      animateIn('#snapshot-detail .item');
    }));
    document.querySelectorAll('[data-snap-del]').forEach((el) => el.addEventListener('click', async () => {
      const id = (el as HTMLElement).dataset.snapDel!;
      if (!confirm(`Delete snapshot ${id}?`)) return;
      await api(`/api/buckets/${currentBucket}/snapshots/${id}`, { method: 'DELETE' });
      toast('Snapshot deleted'); $('#snapshot-detail').innerHTML = ''; await renderSnapshots();
    }));
    animateIn('#snapshot-list .item');
  } catch (e) { panelError('#snapshot-list', e); }
}

async function renderAdminKeyStatus() {
  try {
    const st = await api('/api/admin/key-status');
    $('#admin-key-status').textContent =
      `Admin key: generation ${st.generation}${st.flagged ? ' · FLAGGED (rotation unlocked)' : ' · not flagged'}${st.rotated ? ` · last rotated ${new Date(st.rotated * 1000).toLocaleString()}` : ''}`;
    ($('#rotate-admin-key') as HTMLButtonElement).disabled = !st.flagged;
    ($('#flag-admin-key') as HTMLButtonElement).textContent = st.flagged ? 'Unflag admin key' : 'Flag admin key';
    ($('#flag-admin-key') as HTMLElement).dataset.flagged = st.flagged ? '1' : '';
    if (st.flagged && !sessionStorage.getItem('tb_flag_prompt_admin')) {
      sessionStorage.setItem('tb_flag_prompt_admin', '1');
      if (confirm('This admin key is FLAGGED (shown/shared). Recommended: rotate it now. Rotate now? The new secret is shown once and the old key dies immediately.')) {
        ($('#rotate-admin-key') as HTMLButtonElement).click();
      }
    }
  } catch { /* older backend: leave hint */ }
}

async function renderKeys() {
  const { keys } = await api<{ keys: AccessKey[] }>('/api/keys');
  const flaggedKeys = keys.filter((k) => k.flagged);
  if (flaggedKeys.length && !sessionStorage.getItem('tb_flag_prompt_keys')) {
    sessionStorage.setItem('tb_flag_prompt_keys', '1');
    alert(`Rotation recommended: ${flaggedKeys.length} flagged access key(s) (${flaggedKeys.map((k) => k.id).join(', ')}). Flagged keys were shown/shared — use Rotate in Access keys; the new secret is shown once and the old secret dies immediately.`);
  }
  $('#key-list').innerHTML = keys.length ? keys.map((k) => `
    <div class="item"><span class="name mono">${esc(k.id)}</span>
      <span class="meta">${esc(k.bucket)} · ${esc(k.permission)} · gen ${k.generation || 1}${k.flagged ? ' · FLAGGED' : ''} · ${k.requests || 0} requests${k.quota_bytes ? ` · quota ${fmtBytes(k.quota_bytes)}` : ' · no quota'}</span>
      <span class="actions">
        <button data-flag="${esc(k.id)}">${k.flagged ? 'Unflag' : 'Flag'}</button>
        <button data-rotate="${esc(k.id)}" class="danger" ${k.flagged ? '' : 'disabled title="Only flagged keys can be rotated"'}>Rotate</button>
        <button data-revoke="${esc(k.id)}" class="danger">Revoke</button>
      </span>
    </div>`).join('') : '<p class="empty">No access keys yet.</p>';
  document.querySelectorAll('[data-revoke]').forEach((el) => el.addEventListener('click', async () => {
    await api(`/api/keys/${(el as HTMLElement).dataset.revoke}`, { method: 'DELETE' });
    toast('Key revoked'); await Promise.allSettled([renderKeys(), renderUsage()]);
  }));
  document.querySelectorAll('[data-flag]').forEach((el) => el.addEventListener('click', async () => {
    const id = (el as HTMLElement).dataset.flag;
    const k = keys.find((x) => x.id === id);
    await api(`/api/keys/${id}/flag`, { method: 'POST', body: JSON.stringify({ flagged: !k?.flagged }) });
    toast(k?.flagged ? 'Key unflagged' : 'Key flagged — rotation unlocked'); await renderKeys();
  }));
  document.querySelectorAll('[data-rotate]').forEach((el) => el.addEventListener('click', async () => {
    const id = (el as HTMLElement).dataset.rotate;
    const r = await api(`/api/keys/${id}/rotate`, { method: 'POST' });
    prompt(`New secret for ${id} (generation ${r.generation}) — shown once, old secret is dead. Use as Authorization: Bearer <token>:`, r.token || `${id}.${r.secret}`);
    await renderKeys();
  }));
}

async function renderUsage() {
  try {
    const data = await api('/api/usage');
    const usage: any[] = data.usage || [];
    const keys: any[] = data.keys || [];
    const maxBytes = Math.max(1, ...usage.map((u) => u.bytes));
    $('#usage-list').innerHTML =
      (usage.length ? usage.map((u) => `
        <div class="item col">
          <span class="row-between"><span class="name">${esc(u.bucket)}</span>
          <span class="meta">${u.objects} objects · ${fmtBytes(u.bytes)}</span></span>
          <span class="bar"><span style="width:${pct(u.bytes, maxBytes)}%"></span></span>
        </div>`).join('') : '<p class="empty">No buckets yet.</p>')
      + keys.filter((k) => k.quota_bytes > 0).map((k) => {
          const used = usage.find((u) => u.bucket === k.bucket)?.bytes || 0;
          const p = pct(used, k.quota_bytes);
          return `<div class="item col">
            <span class="row-between"><span class="name mono">${esc(k.id)}</span>
            <span class="meta">${esc(k.bucket)} · bucket ${fmtBytes(used)} of ${fmtBytes(k.quota_bytes)} quota (${p}%) · ${k.requests} requests</span></span>
            <span class="bar ${p >= 90 ? 'hot' : ''}"><span style="width:${p}%"></span></span>
          </div>`;
        }).join('');
    animateIn('#usage-list .item');
  } catch (e) { panelError('#usage-list', e); }
}

async function renderTiers() {
  try {
    const data = await api('/api/tiers/health');
    const tiers: any[] = data.tiers || [];
    $('#tier-list').innerHTML = tiers.map((t) => `
      <div class="item"><span class="name">${esc(t.tier)}</span>
        ${t.tier === 'mega' ? '<span class="badge lock">research only</span>' : ''}
        <span class="meta">${t.objects} objects · ${fmtBytes(t.bytes)}</span></div>`).join('');
    const bs: any[] = data.buckets || [];
    $('#tier-buckets').innerHTML = bs.length ? bs.map((b) => `
      <div class="item"><span class="name">${esc(b.bucket)}</span>
        <span class="meta">placement ${esc(b.placement)}${b.tier_policy ? ` · policy ${esc(b.tier_policy)}` : ''} · ${b.objects} objects</span></div>`).join('') : '';
    animateIn('#tier-list .item');
  } catch (e) { panelError('#tier-list', e); }
}

async function renderDedup() {
  try {
    const d = await api('/api/dedup');
    countUp($('#st-saved'), d.saved_bytes, fmtBytes);
    const savedPct = pct(d.saved_bytes, d.logical_bytes);
    $('#dedup-stats').innerHTML = `
      <div class="item col">
        <span class="row-between"><span class="name">${d.objects} objects</span>
        <span class="meta">logical ${fmtBytes(d.logical_bytes)} · unique ${fmtBytes(d.unique_bytes)} · saved ${fmtBytes(d.saved_bytes)} (${savedPct}%)</span></span>
        <span class="bar"><span style="width:${savedPct}%"></span></span>
      </div>`;
  } catch (e) { panelError('#dedup-stats', e); }
}

async function renderAudit() {
  try {
    const tail = ($('#audit-tail') as HTMLSelectElement).value;
    const { entries } = await api<{ entries: AuditEntry[] }>(`/api/audit?tail=${tail}`);
    $('#audit-list').innerHTML = entries.length ? `
      <table><thead><tr><th>Time</th><th>Method</th><th>Path</th><th>Key</th><th>Remote</th></tr></thead>
      <tbody>${[...entries].reverse().map((e) => `<tr>
        <td>${esc(when(e.ts))}</td><td><span class="badge">${esc(e.method)}</span></td>
        <td class="mono">${esc(e.path)}</td><td class="mono">${esc(e.key_id || '—')}</td>
        <td class="mono">${esc(e.remote || '—')}</td></tr>`).join('')}</tbody></table>`
      : '<p class="empty">No audit entries yet.</p>';
  } catch (e) { panelError('#audit-list', e); }
}

/** Upload with multipart above 8 MB (5 MB parts), single PUT below. */
async function upload(file: File) {
  if (!currentBucket) return toast('Pick a bucket first', true);
  const key = file.name;
  const bar = $('#progress'), fill = $('#progress-bar'), text = $('#progress-text');
  bar.hidden = false;
  const setP = (done: number) => {
    const p = Math.round((done / file.size) * 100) || 0;
    fill.style.width = p + '%';
    text.textContent = `${key} — ${p}% (${fmtBytes(done)} / ${fmtBytes(file.size)})`;
  };
  try {
    if (file.size <= 8 * 1048576) {
      const res = await fetch(`${store.endpoint}/api/buckets/${currentBucket}/objects/${encodeURIComponent(key)}`, {
        method: 'PUT', body: file,
        headers: { Authorization: `Bearer ${store.admin}`, 'Content-Type': file.type || 'application/octet-stream' },
      });
      if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || res.statusText);
      setP(file.size);
    } else {
      const { upload_id } = await api(`/api/buckets/${currentBucket}/multipart`, {
        method: 'POST', body: JSON.stringify({ key, content_type: file.type || 'application/octet-stream' }) });
      const partSize = 5 * 1048576;
      const parts: number[] = [];
      for (let off = 0, n = 1; off < file.size; off += partSize, n++) {
        const chunk = file.slice(off, off + partSize);
        const res = await fetch(`${store.endpoint}/api/multipart/${upload_id}/parts/${n}`, {
          method: 'PUT', body: chunk, headers: { Authorization: `Bearer ${store.admin}` } });
        if (!res.ok) throw new Error(`part ${n} failed`);
        parts.push(n); setP(Math.min(off + partSize, file.size));
      }
      await api(`/api/multipart/${upload_id}/complete`, { method: 'POST', body: JSON.stringify({ parts }) });
    }
    toast(`Uploaded ${key}`);
    await refresh();
  } catch (e) {
    toast(String((e as Error).message || e), true);
  } finally {
    setTimeout(() => { bar.hidden = true; }, 1200);
  }
}

($('#endpoint') as HTMLInputElement).value = store.endpoint || DEFAULT_ENDPOINT;
($('#admin') as HTMLInputElement).value = store.admin;
$('#connect').addEventListener('click', async () => {
  store.endpoint = ($('#endpoint') as HTMLInputElement).value.trim();
  store.admin = ($('#admin') as HTMLInputElement).value.trim();
  try { await refresh(); toast('Connected'); }
  catch (e) { $('#dot').className = ''; toast(`Connect failed: ${(e as Error).message}`, true); }
});
$('#new-bucket').addEventListener('submit', async (e) => {
  e.preventDefault();
  const name = new FormData(e.target as HTMLFormElement).get('name');
  try {
    await api('/api/buckets', { method: 'POST', body: JSON.stringify({ name }) });
    currentBucket = String(name); toast(`Bucket ${name} created`); await refresh();
  } catch (err) { toast((err as Error).message, true); }
});
$('#new-key').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!currentBucket) return toast('Pick a bucket first', true);
  const fd = new FormData(e.target as HTMLFormElement);
  const quotaMb = Number(fd.get('quota_mb') || 0);
  try {
    const k = await api('/api/keys', { method: 'POST',
      body: JSON.stringify({ bucket: currentBucket, permission: fd.get('permission'),
        quota_bytes: quotaMb > 0 ? Math.round(quotaMb * 1048576) : 0 }) });
    prompt(`Access key for ${currentBucket} (shown once — copy now). Use as Authorization: Bearer <token>:`,
      k.token || `${k.id}.${k.secret}`);
    await Promise.allSettled([renderKeys(), renderUsage()]);
  } catch (err) { toast((err as Error).message, true); }
});
$('#upload').addEventListener('change', (e) => {
  const f = (e.target as HTMLInputElement).files?.[0];
  if (f) void upload(f);
});

async function toggleBucket(field: 'enabled' | 'public_read') {
  if (!currentBucket) return toast('Pick a bucket first', true);
  const b = buckets.find((x) => x.name === currentBucket);
  const next = field === 'enabled' ? !b?.versioning : !b?.public_read;
  await api(`/api/buckets/${currentBucket}/versioning`, {
    method: 'PUT', body: JSON.stringify({ [field]: next }) });
  toast(`${field === 'enabled' ? 'Versioning' : 'Public read'} ${next ? 'on' : 'off'} for ${currentBucket}`);
  await refresh();
}
$('#toggle-versioning').addEventListener('click', () => void toggleBucket('enabled'));
$('#toggle-public').addEventListener('click', () => void toggleBucket('public_read'));
$('#show-versions').addEventListener('click', async () => {
  if (!currentBucket) return toast('Pick a bucket first', true);
  const { versions } = await api(`/api/buckets/${currentBucket}/versions`);
  $('#version-list').innerHTML = versions.length ? versions.map((v: any) => `
    <div class="item"><span class="name">${esc(v.key)}</span>
    <span class="meta mono">${esc(v.version_id)}</span>
    <span class="meta">${v.delete_marker ? 'delete marker' : fmtBytes(v.size)}</span></div>`).join('')
    : '<p class="empty">No versions.</p>';
  animateIn('#version-list .item');
});

function needBucket(): boolean {
  if (!currentBucket) { toast('Pick a bucket first', true); return false; }
  return true;
}
$('#toggle-compression').addEventListener('click', async () => {
  if (!needBucket()) return;
  try {
    const r = await api(`/api/buckets/${currentBucket}/compression`, {
      method: 'PUT', body: JSON.stringify({ enabled: !compressionOn }) });
    compressionOn = !!r.compression;
    $('#toggle-compression').textContent = compressionOn ? 'On — turn off' : 'Off — turn on';
    toast(`Compression ${compressionOn ? 'on (new uploads gzip)' : 'off'} for ${currentBucket}`);
  } catch (e) { toast((e as Error).message, true); }
});
$('#lock-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!needBucket()) return;
  const days = Number(($('#lock-days') as HTMLInputElement).value || 0);
  try {
    await api(`/api/buckets/${currentBucket}/object-lock`, {
      method: 'PUT', body: JSON.stringify({ lock_days: days }) });
    toast(days > 0 ? `New objects locked ${days} day(s) in ${currentBucket}` : `Object lock off for ${currentBucket}`);
  } catch (err) { toast((err as Error).message, true); }
});
$('#webhook-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!needBucket()) return;
  const url = ($('#webhook-url') as HTMLInputElement).value.trim();
  try {
    await api(`/api/buckets/${currentBucket}/webhook`, {
      method: 'PUT', body: JSON.stringify({ url }) });
    toast(url ? `Webhook set for ${currentBucket}` : `Webhook cleared for ${currentBucket}`);
  } catch (err) { toast((err as Error).message, true); }
});
$('#placement').addEventListener('change', async (e) => {
  if (!needBucket()) return;
  const placement = (e.target as HTMLSelectElement).value;
  try {
    await api(`/api/buckets/${currentBucket}/placement`, {
      method: 'PUT', body: JSON.stringify({ placement }) });
    toast(`Placement for ${currentBucket}: ${placement}`);
    await renderTiers();
  } catch (err) { toast((err as Error).message, true); await renderBucketSettings(); }
});
$('#tiering-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!needBucket()) return;
  const policy = ($('#tier-policy') as HTMLInputElement).value.trim();
  try {
    await api(`/api/buckets/${currentBucket}/tiering`, {
      method: 'PUT', body: JSON.stringify({ policy }) });
    toast(`Tiering policy saved for ${currentBucket}`);
    await Promise.allSettled([renderBucketSettings(), renderTiers()]);
  } catch (err) { toast((err as Error).message, true); }
});
$('#new-snapshot').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!needBucket()) return;
  const fd = new FormData(e.target as HTMLFormElement);
  try {
    const s = await api(`/api/buckets/${currentBucket}/snapshots`, { method: 'POST',
      body: JSON.stringify({ name: fd.get('name') || '', prefix: fd.get('prefix') || '' }) });
    toast(`Snapshot taken: ${s.objects.length} objects, ${fmtBytes(s.total_bytes)}`);
    await renderSnapshots();
  } catch (err) { toast((err as Error).message, true); }
});
$('#refresh-usage').addEventListener('click', () => void renderUsage());
$('#refresh-tiers').addEventListener('click', () => void renderTiers());
$('#refresh-dedup').addEventListener('click', () => void renderDedup());
$('#refresh-audit').addEventListener('click', () => void renderAudit());
$('#audit-tail').addEventListener('change', () => void renderAudit());
$('#run-scrub').addEventListener('click', async () => {
  $('#scrub-result').innerHTML = '<p class="empty">Scrubbing — hash-verifying every version…</p>';
  try {
    const r = await api('/api/admin/scrub', { method: 'POST',
      body: JSON.stringify(currentBucket ? { bucket: currentBucket } : {}) });
    const corrupt: any[] = r.corrupt || [];
    $('#scrub-result').innerHTML = `
      <div class="item"><span class="name">Scrub ${corrupt.length ? 'found problems' : 'clean'}</span>
      <span class="meta">${r.ok}/${r.checked} versions verified${currentBucket ? ` in ${esc(currentBucket)}` : ''}</span></div>`
      + corrupt.map((c) => `<div class="item"><span class="name">${esc(c.bucket)}/${esc(c.key)}</span>
        <span class="meta">${esc(c.error || `etag/size mismatch (expected ${fmtBytes(c.expected_size)}, got ${fmtBytes(c.actual_size)})`)}</span></div>`).join('');
    toast(corrupt.length ? `Scrub: ${corrupt.length} corrupt` : 'Scrub clean', corrupt.length > 0);
  } catch (e) { panelError('#scrub-result', e); }
});

// Intro animation
anime({ targets: 'header, .card', translateY: [18, 0], opacity: [0, 1],
  delay: anime.stagger(90), duration: 650, easing: 'easeOutCubic' });
anime({ targets: '.drop', translateY: [-4, 4], duration: 1400,
  direction: 'alternate', loop: true, easing: 'easeInOutSine' });
anime({ targets: '.bucket-svg', rotate: [-2, 2], duration: 2200,
  direction: 'alternate', loop: true, easing: 'easeInOutSine' });
$('#flag-admin-key').addEventListener('click', async () => {
  const flagged = ($('#flag-admin-key') as HTMLElement).dataset.flagged === '1';
  await api('/api/admin/flag-key', { method: 'POST', body: JSON.stringify({ flagged: !flagged }) });
  toast(flagged ? 'Admin key unflagged' : 'Admin key flagged — rotation unlocked');
  await renderAdminKeyStatus();
});
$('#rotate-admin-key').addEventListener('click', async () => {
  const r = await api('/api/admin/rotate-key', { method: 'POST' });
  store.admin = r.admin_key;
  ($('#admin') as HTMLInputElement).value = r.admin_key;
  prompt(`New admin key (generation ${r.generation}) — shown once, old key is dead. It is saved in this browser:`, r.admin_key);
  await renderAdminKeyStatus();
});
function syncLibraryLinks() {
  const base = (store.endpoint || DEFAULT_ENDPOINT).replace(/\/$/, '');
  ($('#open-library') as HTMLAnchorElement).href = `${base}/library`;
  let dukani = `${base}/dukani`;
  try { const u = new URL(base); dukani = `${u.protocol}//dukani-pos-ota.${u.host}/`; } catch {}
  ($('#open-dukani-library') as HTMLAnchorElement).href = dukani;
  $('#library-urls').textContent = `${dukani} · ${base}/library · ${base}/dukani`;
}
syncLibraryLinks();
$('#endpoint').addEventListener('change', syncLibraryLinks);
if (store.endpoint && store.admin) $('#connect').dispatchEvent(new Event('click'));
