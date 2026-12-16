import anime from 'animejs';
import './style.css';

interface Bucket { name: string; objects: number; bytes: number; versioning?: boolean; public_read?: boolean }
interface Obj { key: string; size: number; etag: string; content_type: string; modified: number }
interface AccessKey { id: string; bucket: string; permission: string; created: number }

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

let buckets: Bucket[] = [];
let currentBucket = '';

document.querySelector('#app')!.innerHTML = `
<header>
  <div class="brand">
    <svg class="bucket-svg" viewBox="0 0 64 64" aria-hidden="true">
      <path class="bucket-body" d="M10 18 L54 18 L49 56 Q48 60 44 60 L20 60 Q16 60 15 56 Z"/>
      <path class="bucket-rim" d="M8 14 Q32 6 56 14 Q32 22 8 14Z"/>
      <circle class="drop" cx="32" cy="38" r="5"/>
    </svg>
    <div><h1>TinyBucket</h1><p>Custom backup storage · Rust binary · ~4 MB RAM</p></div>
  </div>
  <div class="health"><span id="dot"></span><span id="health-text">not connected</span></div>
</header>

<section class="card connect">
  <h2>Connect</h2>
  <div class="row">
    <input id="endpoint" placeholder="https://bucket.example.com  (backend endpoint)" />
    <input id="admin" type="password" placeholder="Admin key" />
    <button id="connect" class="primary">Connect</button>
  </div>
  <p class="hint">Endpoint + admin key stay in this browser only. Backend is the precompiled Rust binary on your VPS.</p>
  <div class="stats">
    <div><b id="st-buckets">–</b><span>buckets</span></div>
    <div><b id="st-objects">–</b><span>objects</span></div>
    <div><b id="st-bytes">–</b><span>stored</span></div>
    <div><b id="st-rss">–</b><span>backend RAM</span></div>
  </div>
</section>

<main>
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
    <div class="card-head"><h2>Access keys</h2>
      <form id="new-key" class="inline">
        <select name="permission"><option>readwrite</option><option>read</option><option>write</option></select>
        <button class="primary">Create for bucket</button>
      </form>
    </div>
    <div id="key-list" class="list"><p class="empty">Scoped per bucket. Secret shown once.</p></div>
  </section>
</main>
<div id="toast"></div>
<footer>Buckets · scoped keys · presigned URLs · Range downloads · multipart uploads — one Rust binary, filesystem storage.</footer>`;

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
  renderBuckets();
  await renderObjects();
  await renderKeys();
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
      renderBuckets(); await renderObjects();
    }));
  animateIn('#bucket-list .item');
}
async function renderObjects() {
  $('#objects-title').textContent = currentBucket ? `Objects — ${currentBucket}` : 'Objects';
  if (!currentBucket) return;
  const { objects } = await api<{ objects: Obj[] }>(`/api/buckets/${currentBucket}/objects`);
  $('#object-list').innerHTML = objects.length ? objects.map((o) => `
    <div class="item">
      <span class="name">${esc(o.key)}</span>
      <span class="meta">${fmtBytes(o.size)} · ${new Date(o.modified * 1000).toLocaleString()}</span>
      <span class="actions">
        <button data-dl="${esc(o.key)}">Download link</button>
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
  document.querySelectorAll('[data-del]').forEach((el) => el.addEventListener('click', async () => {
    const key = (el as HTMLElement).dataset.del!;
    if (!confirm(`Delete ${key}?`)) return;
    await api(`/api/buckets/${currentBucket}/objects/${key.split('/').map(encodeURIComponent).join('/')}`, { method: 'DELETE' });
    toast('Deleted'); await refresh();
  }));
  animateIn('#object-list .item');
}
async function renderKeys() {
  const { keys } = await api<{ keys: AccessKey[] }>('/api/keys');
  $('#key-list').innerHTML = keys.length ? keys.map((k) => `
    <div class="item"><span class="name mono">${esc(k.id)}</span>
      <span class="meta">${esc(k.bucket)} · ${esc(k.permission)}</span>
      <span class="actions"><button data-revoke="${esc(k.id)}" class="danger">Revoke</button></span>
    </div>`).join('') : '<p class="empty">No access keys yet.</p>';
  document.querySelectorAll('[data-revoke]').forEach((el) => el.addEventListener('click', async () => {
    await api(`/api/keys/${(el as HTMLElement).dataset.revoke}`, { method: 'DELETE' });
    toast('Key revoked'); await renderKeys();
  }));
}

/** Upload with multipart above 8 MB (5 MB parts), single PUT below. */
async function upload(file: File) {
  if (!currentBucket) return toast('Pick a bucket first', true);
  const key = file.name;
  const bar = $('#progress'), fill = $('#progress-bar'), text = $('#progress-text');
  bar.hidden = false;
  const setP = (done: number) => {
    const pct = Math.round((done / file.size) * 100) || 0;
    fill.style.width = pct + '%';
    text.textContent = `${key} — ${pct}% (${fmtBytes(done)} / ${fmtBytes(file.size)})`;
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

$('#endpoint').setAttribute('value', store.endpoint);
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
  const permission = new FormData(e.target as HTMLFormElement).get('permission');
  try {
    const k = await api('/api/keys', { method: 'POST',
      body: JSON.stringify({ bucket: currentBucket, permission }) });
    prompt(`Access key for ${currentBucket} (secret shown once — copy now):`,
      `ID: ${k.id}\nSecret: ${k.secret}`);
    await renderKeys();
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

// Intro animation
anime({ targets: 'header, .card', translateY: [18, 0], opacity: [0, 1],
  delay: anime.stagger(90), duration: 650, easing: 'easeOutCubic' });
anime({ targets: '.drop', translateY: [-4, 4], duration: 1400,
  direction: 'alternate', loop: true, easing: 'easeInOutSine' });
anime({ targets: '.bucket-svg', rotate: [-2, 2], duration: 2200,
  direction: 'alternate', loop: true, easing: 'easeInOutSine' });
if (store.endpoint) $('#connect').dispatchEvent(new Event('click'));
