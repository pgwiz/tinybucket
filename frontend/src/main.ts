import anime from 'animejs';
import './style.css';
import './panels.css';

interface Bucket { name: string; objects: number; bytes: number; versioning?: boolean; public_read?: boolean; public_prefixes?: string[]; library_visible?: boolean; visibility?: string }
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
const fmtBytes = (n: number) => {
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${i === 0 ? v : v.toFixed(v >= 100 ? 1 : 2)} ${units[i]}`;
};
const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
const when = (ts: number) => ts ? new Date(ts * 1000).toLocaleString() : '-';
const pct = (used: number, total: number) => total > 0 ? Math.min(100, Math.round((used / total) * 100)) : 0;


const ICON = {
  overview: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="3" y="3" width="7" height="9" rx="1"/><rect x="14" y="3" width="7" height="5" rx="1"/><rect x="14" y="12" width="7" height="9" rx="1"/><rect x="3" y="16" width="7" height="5" rx="1"/></svg>',
  buckets: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 8h16l-1.6 11a2 2 0 0 1-2 1.7H7.6a2 2 0 0 1-2-1.7L4 8Z"/><path d="M3 8c2.5-2 15.5-2 18 0-2.5 2-15.5 2-18 0Z"/><path d="M7 5.5C8 3.8 10 3 12 3s4 .8 5 2.5"/></svg>',
  keys: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="15" r="4.5"/><path d="m11.2 11.8 8.3-8.3M17 6l3 3M14 9l2.5 2.5"/></svg>',
  usage: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 20V10M10 20V4M16 20v-8M22 20H2"/></svg>',
  audit: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3h9l4 4v14H6z"/><path d="M15 3v4h4M9 12h6M9 16h6"/></svg>',
  library: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5v14Z"/><path d="M4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5"/></svg>',
  objects: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z"/><path d="M14 3v5h5"/></svg>',
  settings: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M19.1 4.9 17 7M7 17l-2.1 2.1"/></svg>',
  snapshot: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8a2 2 0 0 1 2-2h2l2-2.5h6L17 6h2a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><circle cx="12" cy="13" r="3.5"/></svg>',
  tiers: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 9 5-9 5-9-5Z"/><path d="m3 13 9 5 9-5"/></svg>',
  chat: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a8 8 0 0 1-8 8H4l-1 1V12a8 8 0 0 1 8-8h2a8 8 0 0 1 8 8Z"/><path d="M8.5 11h.01M12 11h.01M15.5 11h.01"/></svg>',
  send: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>',
  download: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12m0 0 4-4m-4 4-4-4M4 21h16"/></svg>',
  copy: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
  more: '<svg viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>',
  kebab: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="5" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="12" cy="19" r="1.8"/></svg>',
  search: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7"/><path d="m20.5 20.5-4.8-4.8"/></svg>',
  trash: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M9 7V4h6v3M6.5 7l1 13h9l1-13M10 11v6M14 11v6"/></svg>',
  flag: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 21V4h12l-2.5 4L17 12H5"/></svg>',
  refresh: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 12a8 8 0 1 1-2.3-5.6M20 3v4.5h-4.5"/></svg>',
  globe: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.7 3.8 9S14.5 18.4 12 21c-2.5-2.6-3.8-5.7-3.8-9S9.5 5.6 12 3Z"/></svg>',
  lock: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/></svg>',
  eye: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z"/><circle cx="12" cy="12" r="3"/></svg>',
  ban: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="m5.5 5.5 13 13"/></svg>',
  alert: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4 2.8 20h18.4L12 4Z"/><path d="M12 10v4.5M12 17.5h.01"/></svg>',
  plus: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>',
  shield: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 5 5.5v5c0 4.5 3 8.4 7 10 4-1.6 7-5.5 7-10v-5Z"/><path d="m9 12 2 2 4-4"/></svg>',
};
const icon = (name: keyof typeof ICON) => `<span class="ic" aria-hidden="true">${ICON[name]}</span>`;

let buckets: Bucket[] = [];
let currentBucket = '';
let compressionOn = false;
let lastObjects: Obj[] = [];
let lastKeys: AccessKey[] = [];
let lastSnapshots: Snapshot[] = [];

document.querySelector('#app')!.innerHTML = `
<header>
  <div class="brand">
    <img class="brand-logo" src="/logo.svg" alt="TinyBucket logo" width="30" height="30" />
    <div><h1>Tiny<b>Bucket</b></h1><p>Custom backup storage<span> - <span id="brand-version">backend</span></span></p></div>
  </div>
  <div class="health"><span id="dot"></span><span id="health-text">not connected</span></div>
  <button class="iconbtn" id="refresh-all" aria-label="Refresh">${icon('refresh')}</button>
</header>

<div class="panel" data-panel="overview">
  <div class="head"><div class="kicker">Overview</div><h2>Every bucket, one page.</h2>
  <p>Buckets, scoped keys, snapshots, dedup and tiers - one Rust binary, filesystem storage. Private buckets never appear in the public library.</p></div>
  <div class="stats">
    <div><b id="st-buckets">-</b><span>Buckets</span></div>
    <div><b id="st-objects">-</b><span>Objects</span></div>
    <div><b id="st-bytes">-</b><span>Stored</span></div>
    <div><b id="st-saved">-</b><span>Dedup saved</span></div>
    <div><b id="st-rss">-</b><span>Backend RAM</span></div>
  </div>
  <div class="alertcard" id="admin-flag-alert" hidden>
    <div class="kicker">Rotation prompt</div><h3>Rotate the admin key now.</h3>
    <p>This admin key is flagged (shown or shared). Rotation generates a new secret, shown once, and the old key dies immediately. Harmful operation: hold 3 seconds, then tick the checkbox in the popup.</p>
    <div class="row"><button id="rotate-admin-key" class="holdbtn" disabled>
      <span class="holdtrack"><span class="holdfill"></span></span>${icon('refresh')}
      <span>Hold 3 seconds to rotate admin key<small>Release early and it cancels. Nothing happens on a tap.</small></span>
      <span class="holdsecs">3.0s</span></button></div>
  </div>
  <section class="card">
    <div class="sect"><h2>${icon('overview')} Connect</h2></div>
    <div class="form">
      <div class="row">
        <input id="endpoint" placeholder="https://bucket.pgwiz.cloud (backend endpoint)" />
        <input id="admin" type="password" placeholder="Admin key" />
        <button id="connect" class="primary">Connect</button>
      </div>
      <p class="hint">Endpoint + admin key stay in this browser only. Backend is the precompiled Rust binary on your VPS.</p>
      <div class="row" id="admin-key-row" style="margin-top:10px">
        <span class="hint" id="admin-key-status">Admin key: connect to check flag/generation.</span>
        <button id="flag-admin-key">${icon('flag')} Flag admin key</button>
      </div>
      <p class="hint">Flag a key that was shown or shared; only flagged keys can be rotated.</p>
    </div>
  </section>
  <section class="card">
    <div class="sect"><h2>${icon('library')} Public library</h2></div>
    <div class="form">
      <p class="hint">Visually browse public buckets like a library - folders, versions and platforms, no login. Private buckets never appear.</p>
      <div class="row" style="margin-top:8px">
        <a class="primary-btn" id="open-library" href="https://bucket.pgwiz.cloud/library" target="_blank" rel="noopener">${icon('library')} Open library</a>
        <a class="primary-btn" id="open-private-access" href="https://bucket.pgwiz.cloud/library/access" target="_blank" rel="noopener">${icon('keys')} Private access</a>
        <a class="primary-btn" href="/api-docs.html">${icon('audit')} API docs</a>
      </div>
      <p class="hint mono" id="library-urls" style="margin-top:8px">https://bucket.pgwiz.cloud/library</p>
    </div>
  </section>
</div>

<div class="panel" data-panel="buckets" hidden>
  <div class="head"><div class="kicker">Buckets and objects</div><h2>Buckets.</h2>
  <p>Tap a bucket to open its objects. Three dots, right-click or long-press a row for its menu.</p></div>
  <section class="card">
    <div class="searchwrap"><label class="search">${icon('search')}<input id="bucket-search" type="search" placeholder="Search buckets" aria-label="Search buckets" autocomplete="off"></label>
    <p class="count" id="bucket-count"></p></div>
    <div class="form">
      <form id="new-bucket" class="inline"><input name="name" placeholder="new-bucket" required pattern="[a-z0-9-]{3,63}" aria-label="New bucket name"/><button class="primary">${icon('plus')} Create bucket</button></form>
      <p class="hint">New buckets start private until published.</p>
    </div>
    <div class="sect"><h2>${icon('buckets')} Buckets</h2></div>
    <div id="bucket-list" class="list"><p class="empty">Connect to load buckets.</p></div>
  </section>

  <section class="card">
    <div class="sect"><h2 id="objects-title">${icon('objects')} Objects</h2><span class="sp"></span>
      <label class="upload primary-btn">${icon('plus')} Upload<input id="upload" type="file" hidden /></label></div>
    <div class="searchwrap"><label class="search">${icon('search')}<input id="object-search" type="search" placeholder="Search objects" aria-label="Search objects" autocomplete="off"></label>
    <p class="count" id="object-count"></p></div>
    <div class="form"><div class="row">
      <button id="toggle-versioning">Toggle versioning</button>
      <button id="toggle-public">Toggle public read</button>
      <button id="show-versions">Versions</button>
    </div></div>
    <div id="version-list" class="list"></div>
    <div id="progress" class="progress" hidden><div id="progress-bar"></div><span id="progress-text"></span></div>
    <div id="object-list" class="list"><p class="empty">Pick a bucket.</p></div>
  </section>

  <section class="card">
    <div class="sect"><h2 id="settings-title">${icon('settings')} Bucket settings</h2></div>
    <div class="kv"><span>Compression (gzip)</span><button id="toggle-compression">-</button></div>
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
    <div class="form"><p class="hint">Policy format: stage:age-days:tier, comma separated. Planner only - move bytes with the tier scripts, then objects show their tier.</p></div>
    <div id="tier-candidates" class="list"></div>
  </section>

  <section class="card">
    <div class="sect"><h2 id="snapshots-title">${icon('snapshot')} Snapshots</h2></div>
    <div class="form">
      <form id="new-snapshot" class="inline">
        <input name="name" placeholder="name (optional)" />
        <input name="prefix" placeholder="prefix (optional)" />
        <button class="primary">Take snapshot</button>
      </form>
      <p class="hint">Named restore points: a manifest of keys, sizes, etags and versions at this moment.</p>
    </div>
    <div id="snapshot-list" class="list"><p class="empty">Connect to load snapshots.</p></div>
    <div id="snapshot-detail" class="list"></div>
  </section>
</div>

<div class="panel" data-panel="keys" hidden>
  <div class="head"><div class="kicker">Access keys</div><h2>Scoped keys.</h2>
  <p>Scoped per bucket. Secret shown once, with an arranged message to forward privately. They enter it at the private access page to see the full bucket within scope, including private files.</p></div>
  <div class="alertcard" id="flagged-keys-alert" hidden>
    <div class="kicker">Rotate keys</div><h3>Flagged keys need rotation.</h3>
    <p id="flagged-keys-text"></p>
    <p style="margin-top:6px">Rotate from a key row menu (three dots, right-click or long-press): hold 3 seconds, then tick the checkbox. The new secret is shown once and the old secret dies immediately.</p>
  </div>
  <section class="card">
    <div class="sect"><h2>${icon('keys')} Access keys and quotas</h2></div>
    <div class="searchwrap"><label class="search">${icon('search')}<input id="key-search" type="search" placeholder="Search keys" aria-label="Search keys" autocomplete="off"></label>
    <p class="count" id="key-count"></p></div>
    <div id="key-list" class="list"><p class="empty">Scoped per bucket. Secret shown once.</p></div>
  </section>
  <section class="card">
    <div class="sect"><h2>${icon('plus')} Generate key</h2></div>
    <div class="form">
      <p class="hint">For bucket: <b id="key-bucket-label">pick a bucket first</b></p>
      <form id="new-key" class="inline" style="margin-top:8px">
        <select name="permission" aria-label="Permission"><option>readwrite</option><option>read</option><option>write</option></select>
        <input name="quota_mb" type="number" min="0" step="1" placeholder="quota MB (0 = none)" />
        <button class="primary">${icon('keys')} Create for bucket</button>
      </form>
    </div>
    <div id="new-key-box"></div>
  </section>
</div>

<div class="panel" data-panel="usage" hidden>
  <div class="head"><div class="kicker">Usage and tiers</div><h2>Usage, dedup and tiers.</h2>
  <p>Per-bucket bytes, per-key quota and requests, tier health, dedup and integrity.</p></div>
  <section class="card">
    <div class="sect"><h2>${icon('usage')} Usage</h2><span class="sp"></span><button id="refresh-usage">${icon('refresh')} Refresh</button></div>
    <div id="usage-list" class="list"><p class="empty">Per-bucket bytes and per-key quota/requests.</p></div>
  </section>
  <section class="card">
    <div class="sect"><h2>${icon('tiers')} Storage tiers</h2><span class="sp"></span><button id="refresh-tiers">${icon('refresh')} Refresh</button></div>
    <div class="form"><p class="hint">External tiers hold encrypted blobs only; credentials stay in client-side env, never on the server. MEGA is research-only (no official API).</p></div>
    <div id="tier-list" class="list"><p class="empty">Connect to load tier health.</p></div>
    <div id="tier-buckets" class="list"></div>
  </section>
  <section class="card">
    <div class="sect"><h2>${icon('shield')} Dedup and integrity</h2><span class="sp"></span>
      <span class="inline"><button id="refresh-dedup">${icon('refresh')} Refresh</button><button id="run-scrub">Run scrub</button></span></div>
    <div id="dedup-stats" class="list"><p class="empty">Content-hash dedup across buckets.</p></div>
    <div id="scrub-result" class="list"></div>
  </section>
</div>

<div class="panel" data-panel="more" hidden>
  <div class="head"><div class="kicker">More</div><h2>Audit, library, access.</h2>
  <p>Everything that does not need a thumb slot every day.</p></div>
  <section class="card"><div class="list">
    <a class="item" id="more-library" href="https://bucket.pgwiz.cloud/library" target="_blank" rel="noopener">
      <span class="rowic green">${icon('library')}</span>
      <span class="main"><span class="name">Public library</span><span class="meta">Browse public buckets, no login. Private buckets never appear.</span></span></a>
    <a class="item" id="more-private-access" href="https://bucket.pgwiz.cloud/library/access" target="_blank" rel="noopener">
      <span class="rowic amber">${icon('keys')}</span>
      <span class="main"><span class="name">Private access page</span><span class="meta">Enter a scoped key - full bucket within scope, private files included.</span></span></a>
    <a class="item" href="/api-docs.html">
      <span class="rowic">${icon('audit')}</span>
      <span class="main"><span class="name">API docs</span><span class="meta">Backend endpoints for buckets, objects and keys.</span></span></a>
  </div></section>
  <section class="card">
    <div class="sect"><h2>${icon('audit')} Audit log</h2><span class="sp"></span>
      <span class="inline">
        <select id="audit-tail" aria-label="Audit entries"><option>50</option><option selected>100</option><option>500</option></select>
        <button id="refresh-audit">${icon('refresh')} Refresh</button>
      </span></div>
    <div id="audit-list" class="audit"><p class="empty">Append-only request log (admin).</p></div>
  </section>
</div>

<footer>Buckets - scoped keys + quotas - versioning - snapshots - dedup - compression - object lock - webhooks - tiers - audit. One Rust binary, filesystem storage.</footer>

<nav class="bottomnav" role="tablist" aria-label="TinyBucket sections">
  <button role="tab" data-tab="overview">${icon('overview')}<span>Overview</span></button>
  <button role="tab" data-tab="buckets">${icon('buckets')}<span>Buckets</span></button>
  <button role="tab" data-tab="keys">${icon('keys')}<span>Keys</span></button>
  <button role="tab" data-tab="usage">${icon('usage')}<span>Usage</span></button>
  <button role="tab" data-tab="more">${icon('more')}<span>More</span></button>
</nav>

<div class="sheetwrap" id="sheetwrap"><div class="sheet" role="dialog" aria-modal="true" aria-labelledby="sheettitle">
  <div class="grab"></div><h3 id="sheettitle">Actions<span id="sheetsub"></span></h3><div id="sheetacts"></div>
</div></div>
<div class="popupwrap" id="popupwrap"><div class="popup" role="alertdialog" aria-modal="true" aria-labelledby="popuptitle">
  <div class="kicker">Confirm - harmful operation</div><h3 id="popuptitle">Confirm</h3><p id="popupbody"></p>
  <label class="check"><input type="checkbox" id="allow-box"><span id="allow-label">I understand this cannot be undone.</span></label>
  <div class="actions"><button id="popup-cancel">Cancel</button><button class="primary" id="popup-confirm" disabled>Confirm</button></div>
  <p class="hint" style="margin-top:8px">The confirm button stays off until the checkbox is ticked. Cancel does nothing.</p>
</div></div>
<div id="toast"></div>`;

function toast(msg: string, bad = false) {
  const t = $('#toast');
  t.textContent = msg;
  t.className = bad ? 'show bad' : 'show';
  anime({ targets: t, translateY: [16, 0], opacity: [0, 1], duration: 350, easing: 'easeOutCubic' });
  setTimeout(() => { t.classList.remove('show'); anime({ targets: t, opacity: 0, duration: 250, easing: 'easeOutCubic' }); }, 4200);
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

/* ---- v3 shell: action sheet, hold-to-confirm, search-expand ---- */
interface MenuAction { icon: keyof typeof ICON; label: string; sub?: string; danger?: boolean; disabled?: boolean; run: () => void | Promise<void> }
let suppressClickUntil = 0;

function closeSheet() { $('#sheetwrap').classList.remove('on'); }
function openSheet(title: string, sub: string, actions: (MenuAction | null)[]) {
  const titleEl = $('#sheettitle');
  titleEl.childNodes[0].textContent = title;
  $('#sheetsub').textContent = sub;
  const acts = $('#sheetacts');
  acts.innerHTML = actions.map((a, i) => a === null ? '<div class="sep"></div>'
    : a.danger
      ? `<button class="act holdbtn" data-act="${i}" ${a.disabled ? 'disabled' : ''}>
           <span class="holdtrack"><span class="holdfill"></span></span>${icon(a.icon)}
           <span>Hold 3 seconds: ${esc(a.label)}<small>${esc(a.sub || 'Release early and it cancels. Then a popup asks for a checkbox.')}</small></span>
           <span class="holdsecs">3.0s</span></button>`
      : `<button class="act" data-act="${i}" ${a.disabled ? 'disabled' : ''}>${icon(a.icon)}<span>${esc(a.label)}${a.sub ? `<small style="display:block;color:var(--muted);font-size:12px;margin-top:2px">${esc(a.sub)}</small>` : ''}</span></button>`
  ).join('');
  acts.querySelectorAll<HTMLElement>('[data-act]').forEach((el) => {
    const a = actions[Number(el.dataset.act)]!;
    if (a.danger) bindHold(el as HTMLButtonElement, () => openHarmful(a.label, a.run));
    else el.addEventListener('click', () => { closeSheet(); void a.run(); });
  });
  $('#sheetwrap').classList.add('on');
}
$('#sheetwrap').addEventListener('click', (e) => { if (e.target === e.currentTarget) closeSheet(); });

let harmfulRun: (() => void | Promise<void>) | null = null;
function openHarmful(label: string, run: () => void | Promise<void>) {
  harmfulRun = run;
  const verb = label.split(' ')[0];
  $('#popuptitle').textContent = `Confirm: ${label}`;
  $('#popupbody').textContent = `${label} cannot be undone. Anyone using this loses access immediately.`;
  $('#allow-label').textContent = `I understand this cannot be undone. Allow ${verb.toLowerCase()}.`;
  $('#popup-confirm').textContent = verb;
  ($('#allow-box') as HTMLInputElement).checked = false;
  ($('#popup-confirm') as HTMLButtonElement).disabled = true;
  closeSheet();
  $('#popupwrap').classList.add('on');
}
function closePopup() { $('#popupwrap').classList.remove('on'); harmfulRun = null; }
$('#allow-box').addEventListener('change', (e) => {
  ($('#popup-confirm') as HTMLButtonElement).disabled = !(e.target as HTMLInputElement).checked;
});
$('#popup-cancel').addEventListener('click', closePopup);
$('#popupwrap').addEventListener('click', (e) => { if (e.target === e.currentTarget) closePopup(); });
$('#popup-confirm').addEventListener('click', async () => {
  if (!($('#allow-box') as HTMLInputElement).checked || !harmfulRun) return;
  const run = harmfulRun; closePopup();
  try { await run(); } catch (e) { toast((e as Error).message, true); }
});
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') { closeSheet(); closePopup(); } });

/* Press and hold 3s: visible bar + countdown, release early cancels. */
function bindHold(btn: HTMLButtonElement, onDone: () => void) {
  if (btn.dataset.holdBound) return;
  btn.dataset.holdBound = '1';
  let raf = 0, start = 0, lastTick = 4, done = false;
  const fill = btn.querySelector<HTMLElement>('.holdfill');
  const secs = btn.querySelector<HTMLElement>('.holdsecs');
  const reset = () => {
    cancelAnimationFrame(raf); raf = 0; btn.classList.remove('holding');
    if (fill) fill.style.width = '0%';
    if (secs) secs.textContent = '3.0s';
  };
  const step = (t: number) => {
    const el = t - start, pctDone = Math.min(100, el / 30), left = Math.max(0, 3 - el / 1000);
    if (fill) fill.style.width = pctDone + '%';
    if (secs) secs.textContent = left.toFixed(1) + 's';
    const tick = Math.ceil(left);
    if (tick < lastTick && tick > 0) { lastTick = tick; navigator.vibrate?.(25); }
    if (pctDone >= 100) { done = true; reset(); navigator.vibrate?.([60, 40, 60]); onDone(); }
    else raf = requestAnimationFrame(step);
  };
  const begin = (e: Event) => {
    if (raf || btn.disabled) return;
    e.preventDefault(); done = false; lastTick = 4; btn.classList.add('holding');
    const pe = e as PointerEvent;
    try { btn.setPointerCapture(pe.pointerId); } catch { /* touch path */ }
    start = performance.now(); raf = requestAnimationFrame(step);
  };
  const end = () => { if (!done) reset(); };
  btn.addEventListener('pointerdown', begin);
  btn.addEventListener('touchstart', begin, { passive: false });
  ['pointerup', 'pointercancel', 'touchend', 'touchcancel'].forEach((ev) => btn.addEventListener(ev, end));
  btn.addEventListener('contextmenu', (e) => e.preventDefault());
  btn.addEventListener('click', (e) => e.preventDefault());
}

function applySearch(inputId: string, listId: string, countId: string) {
  const inp = document.getElementById(inputId) as HTMLInputElement | null;
  if (!inp) return;
  const q = inp.value.trim().toLowerCase();
  let shown = 0;
  document.querySelectorAll<HTMLElement>(`#${listId} .item[data-search]`).forEach((r) => {
    const ok = !q || (r.dataset.search || '').includes(q);
    r.classList.toggle('hide', !ok);
    if (ok) shown++;
  });
  const c = document.getElementById(countId);
  if (c) c.textContent = q ? `${shown} shown` : '';
}
function wireSearch(inputId: string, listId: string, countId: string) {
  document.getElementById(inputId)?.addEventListener('input', () => applySearch(inputId, listId, countId));
}
wireSearch('bucket-search', 'bucket-list', 'bucket-count');
wireSearch('object-search', 'object-list', 'object-count');
wireSearch('key-search', 'key-list', 'key-count');

/* Row actions - existing API calls only, surfaced via kebab/right-click/long-press */
async function selectBucket(name: string) {
  currentBucket = name;
  renderBuckets();
  await Promise.allSettled([renderObjects(), renderBucketSettings(), renderSnapshots()]);
}
async function downloadObject(key: string) {
  const p = await api('/api/presign', { method: 'POST',
    body: JSON.stringify({ method: 'GET', bucket: currentBucket, key, expires_in: 3600 }) });
  await navigator.clipboard.writeText(store.endpoint + p.url).catch(() => {});
  toast('Presigned link copied (1 hour)');
}
async function toggleObjectHold(o: Obj) {
  await api(`/api/buckets/${currentBucket}/legal-hold`, { method: 'POST',
    body: JSON.stringify({ key: o.key, hold: !o.legal_hold }) });
  toast(o.legal_hold ? 'Legal hold released' : 'Legal hold set');
  await renderObjects();
}
async function deleteObject(key: string) {
  await api(`/api/buckets/${currentBucket}/objects/${key.split('/').map(encodeURIComponent).join('/')}`, { method: 'DELETE' });
  toast('Deleted'); await refresh();
}
async function viewSnapshot(id: string) {
  const m = await api(`/api/buckets/${currentBucket}/snapshots/${id}`);
  $('#snapshot-detail').innerHTML = `<p class="hint" style="padding:10px 12px 0">Snapshot ${esc(m.name || m.id)} - ${m.objects.length} objects, ${fmtBytes(m.total_bytes)}</p>`
    + m.objects.slice(0, 50).map((o: any) => `
      <div class="item"><span class="rowic">${icon('objects')}</span>
      <span class="main"><span class="name">${esc(o.key)}</span>
      <span class="meta">${fmtBytes(o.size)} - <span class="mono">${esc(String(o.etag).slice(0, 12))}...</span></span></span></div>`).join('');
  animateIn('#snapshot-detail .item');
}
async function deleteSnapshot(id: string) {
  await api(`/api/buckets/${currentBucket}/snapshots/${id}`, { method: 'DELETE' });
  toast('Snapshot deleted'); $('#snapshot-detail').innerHTML = ''; await renderSnapshots();
}
async function flagKey(k: AccessKey) {
  await api(`/api/keys/${k.id}/flag`, { method: 'POST', body: JSON.stringify({ flagged: !k.flagged }) });
  toast(k.flagged ? 'Key unflagged' : 'Key flagged - rotation unlocked'); await renderKeys();
}
async function rotateKey(k: AccessKey) {
  const r = await api(`/api/keys/${k.id}/rotate`, { method: 'POST' });
  const old = k as any;
  showKeyBox({ title: `New secret for ${k.id} (generation ${r.generation}), old secret is dead`,
    token: r.token || `${k.id}.${r.secret}`, bucket: r.bucket || old?.bucket || currentBucket,
    permission: r.permission || old?.permission, prefix: r.prefix ?? old?.prefix, expires: r.expires ?? old?.expires });
  await renderKeys();
}
async function revokeKey(k: AccessKey) {
  await api(`/api/keys/${k.id}`, { method: 'DELETE' });
  toast('Key revoked'); await Promise.allSettled([renderKeys(), renderUsage()]);
}

function bucketMenu(b: Bucket) {
  const base = (store.endpoint || DEFAULT_ENDPOINT).replace(/\/$/, '');
  openSheet(b.name, 'Same list: three dots, long-press, desktop right-click.', [
    { icon: 'eye', label: 'Open objects', run: async () => { await selectBucket(b.name); $('#objects-title').scrollIntoView({ behavior: 'smooth', block: 'start' }); } },
    { icon: 'keys', label: 'Generate scoped key', sub: `For ${b.name}`, run: async () => { await selectBucket(b.name); showTab('keys'); } },
    { icon: 'copy', label: 'Copy library URL', run: async () => { await navigator.clipboard.writeText(`${base}/library/${encodeURIComponent(b.name)}/`).catch(() => {}); toast('Library URL copied'); } },
    { icon: 'snapshot', label: 'Create snapshot', run: async () => { await selectBucket(b.name); document.querySelector<HTMLInputElement>('#new-snapshot input[name=name]')?.focus(); } },
    null,
    { icon: 'globe', label: b.public_read ? 'Make private (public read off)' : 'Make public read', run: async () => { await selectBucket(b.name); await toggleBucket('public_read'); } },
    { icon: 'objects', label: b.versioning ? 'Turn versioning off' : 'Turn versioning on', run: async () => { await selectBucket(b.name); await toggleBucket('enabled'); } },
  ]);
}
function objectMenu(o: Obj) {
  openSheet(o.key, `${currentBucket} - ${fmtBytes(o.size)} - ${when(o.modified)}`, [
    { icon: 'download', label: 'Download link (1 hour)', run: () => downloadObject(o.key) },
    { icon: 'lock', label: o.legal_hold ? 'Release legal hold' : 'Set legal hold', run: () => toggleObjectHold(o) },
    null,
    { icon: 'trash', label: `Delete object ${o.key}`, danger: true, run: () => deleteObject(o.key) },
  ]);
}
function keyMenu(k: AccessKey) {
  openSheet(k.id, `${k.bucket} - ${k.permission} - generation ${k.generation || 1}${k.flagged ? ' - FLAGGED' : ''}`, [
    { icon: 'flag', label: k.flagged ? 'Unflag key' : 'Flag for rotation', run: () => flagKey(k) },
    { icon: 'refresh', label: `Rotate key ${k.id}`, danger: true, disabled: !k.flagged,
      sub: k.flagged ? 'New secret shown once, old secret dies immediately.' : 'Only flagged keys can be rotated. Flag it first.',
      run: () => rotateKey(k) },
    null,
    { icon: 'ban', label: `Revoke key ${k.id}`, danger: true, run: () => revokeKey(k) },
  ]);
}
function snapshotMenu(sn: Snapshot) {
  openSheet(sn.name || sn.id, `${sn.objects} objects - ${fmtBytes(sn.total_bytes)} - ${when(sn.created)}`, [
    { icon: 'eye', label: 'View snapshot', run: () => viewSnapshot(sn.id) },
    null,
    { icon: 'trash', label: `Delete snapshot ${sn.name || sn.id}`, danger: true, run: () => deleteSnapshot(sn.id) },
  ]);
}
function openRowMenu(kind: string, id: string) {
  if (kind === 'bucket') { const b = buckets.find((x) => x.name === id); if (b) bucketMenu(b); }
  else if (kind === 'object') { const o = lastObjects.find((x) => x.key === id); if (o) objectMenu(o); }
  else if (kind === 'key') { const k = lastKeys.find((x) => x.id === id); if (k) keyMenu(k); }
  else if (kind === 'snapshot') { const sn = lastSnapshots.find((x) => x.id === id); if (sn) snapshotMenu(sn); }
}
document.addEventListener('click', (e) => {
  const kebab = (e.target as HTMLElement).closest<HTMLElement>('[data-kebab]');
  if (kebab) { e.stopPropagation(); e.preventDefault(); openRowMenu(kebab.dataset.kebab!, kebab.dataset.id!); }
});
document.addEventListener('contextmenu', (e) => {
  const t = e.target as HTMLElement;
  const row = t.closest<HTMLElement>('[data-menu-row]');
  if (row) { e.preventDefault(); openRowMenu(row.dataset.menuRow!, row.dataset.id!); return; }
  if (t.closest('.panel') && !t.closest('input,select,textarea,button,a,.sheet,.popup,.bottomnav,header,.tokenbox,code')) {
    e.preventDefault();
    openSheet('TinyBucket', 'Quick actions.', [
      { icon: 'plus', label: 'Create bucket', run: () => { showTab('buckets'); document.querySelector<HTMLInputElement>('#new-bucket input[name=name]')?.focus(); } },
      { icon: 'refresh', label: 'Refresh', run: async () => { try { await refresh(); toast('Refreshed'); } catch (err) { toast((err as Error).message, true); } } },
      { icon: 'keys', label: 'Generate key', run: () => showTab('keys') },
    ]);
  }
});
let pressTimer = 0, pressX = 0, pressY = 0;
document.addEventListener('pointerdown', (e) => {
  pressX = e.clientX; pressY = e.clientY;
  const t = e.target as HTMLElement;
  const row = t.closest<HTMLElement>('[data-menu-row]');
  if (!row || t.closest('[data-kebab],button,a,input,select')) return;
  window.clearTimeout(pressTimer);
  pressTimer = window.setTimeout(() => {
    suppressClickUntil = Date.now() + 600;
    navigator.vibrate?.(30);
    openRowMenu(row.dataset.menuRow!, row.dataset.id!);
  }, 550);
});
['pointerup', 'pointercancel'].forEach((ev) =>
  document.addEventListener(ev, () => window.clearTimeout(pressTimer), { passive: true }));
document.addEventListener('pointermove', (e) => {
  if (Math.hypot(e.clientX - pressX, e.clientY - pressY) > 12) window.clearTimeout(pressTimer);
}, { passive: true });


async function refresh() {
  const health = await api('/healthz');
  $('#dot').className = 'on';
  const up = health.uptime_s >= 86400 ? `${Math.floor(health.uptime_s / 86400)}d`
    : health.uptime_s >= 3600 ? `${Math.floor(health.uptime_s / 3600)}h`
    : health.uptime_s >= 60 ? `${Math.floor(health.uptime_s / 60)}m` : `${health.uptime_s}s`;
  $('#health-text').textContent = `v${health.version} - up ${up}`;
  $('#brand-version').textContent = `backend v${health.version}`;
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
function bucketVisibility(b: Bucket): { label: string; cls: string; detail: string } {
  if (b.visibility === 'public' || b.public_read) return { label: 'Public', cls: 'pub', detail: 'public' };
  if (b.visibility === 'partial' || (b.public_prefixes || []).length)
    return { label: 'Partly public', cls: 'part', detail: 'partly public: ' + (b.public_prefixes || []).join(', ') };
  return { label: 'Private', cls: 'priv', detail: 'private - admin only, not in library' };
}
function renderBuckets() {
  const label = document.getElementById('key-bucket-label');
  if (label) label.textContent = currentBucket || 'pick a bucket first';
  $('#bucket-list').innerHTML = buckets.length ? buckets.map((b) => {
    const v = bucketVisibility(b);
    return `
    <div class="item ${b.name === currentBucket ? 'active' : ''}" data-menu-row="bucket" data-id="${esc(b.name)}"
      data-search="${esc((b.name + ' ' + v.detail).toLowerCase())}" role="button" tabindex="0" aria-label="Open bucket ${esc(b.name)}">
      <span class="rowic ${v.cls === 'pub' ? 'green' : v.cls === 'part' ? 'red' : 'amber'}">${icon('buckets')}</span>
      <span class="main"><span class="name">${esc(b.name)}</span>
      <span class="meta">${b.objects} objects - ${fmtBytes(b.bytes)}${b.versioning ? ' - versioning on' : ''} - ${esc(v.detail)}</span></span>
      <span class="badge ${v.cls}">${v.label}</span>
      <button class="kebab" data-kebab="bucket" data-id="${esc(b.name)}" aria-label="Actions for ${esc(b.name)}">${ICON.kebab}</button>
    </div>`;
  }).join('') : '<p class="empty">No buckets yet. Create one above.</p>';
  document.querySelectorAll<HTMLElement>('[data-menu-row="bucket"]').forEach((el) => {
    el.addEventListener('click', async (e) => {
      if ((e.target as HTMLElement).closest('[data-kebab]') || Date.now() < suppressClickUntil) return;
      await selectBucket(el.dataset.id!);
    });
    el.addEventListener('keydown', async (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); await selectBucket(el.dataset.id!); }
    });
  });
  applySearch('bucket-search', 'bucket-list', 'bucket-count');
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
  $('#objects-title').innerHTML = `${icon('objects')} Objects${currentBucket ? ` - ${esc(currentBucket)}` : ''}`;
  if (!currentBucket) { lastObjects = []; $('#object-list').innerHTML = '<p class="empty">Pick a bucket.</p>'; return; }
  const { objects } = await api<{ objects: Obj[] }>(`/api/buckets/${currentBucket}/objects`);
  lastObjects = objects;
  $('#objects-title').innerHTML = `${icon('objects')} Objects - ${esc(currentBucket)} (${objects.length})`;
  $('#object-list').innerHTML = objects.length ? objects.map((o) => `
    <div class="item" data-menu-row="object" data-id="${esc(o.key)}" data-search="${esc(o.key.toLowerCase())}">
      <span class="rowic">${icon('objects')}</span>
      <span class="main"><span class="name">${esc(o.key)}</span>
      <span class="meta">${fmtBytes(o.size)} - ${when(o.modified)}</span>
      ${objBadges(o) ? `<span class="badges">${objBadges(o)}</span>` : ''}</span>
      <button class="kebab" data-kebab="object" data-id="${esc(o.key)}" aria-label="Actions for ${esc(o.key)}">${ICON.kebab}</button>
    </div>`).join('') : '<p class="empty">Empty bucket. Upload a backup.</p>';
  applySearch('object-search', 'object-list', 'object-count');
  animateIn('#object-list .item');
}

async function renderBucketSettings() {
  $('#settings-title').innerHTML = `${icon('settings')} Bucket settings${currentBucket ? ` - ${esc(currentBucket)}` : ''}`;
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
    $('#toggle-compression').textContent = compressionOn ? 'On - turn off' : 'Off - turn on';
    ($('#lock-days') as HTMLInputElement).value = String(lock.lock_days || 0);
    ($('#webhook-url') as HTMLInputElement).value = hook.webhook_url || '';
    ($('#placement') as HTMLSelectElement).value = place.placement || 'local';
    ($('#tier-policy') as HTMLInputElement).value = tiering.policy || '';
    const cand: any[] = tiering.candidates || [];
    $('#tier-candidates').innerHTML = cand.length
      ? `<p class="hint">${cand.length} object(s) due to move:</p>` + cand.slice(0, 20).map((c) => `
        <div class="item"><span class="rowic">${icon('tiers')}</span><span class="main"><span class="name">${esc(c.key)}</span>
        <span class="meta">${fmtBytes(c.size)} - ${c.age_days}d old - ${esc(c.from_tier)} to ${esc(c.to_tier)} (${esc(c.stage)})</span></span></div>`).join('')
      : '<p class="empty">No objects due to move under this policy.</p>';
  } catch (e) { panelError('#tier-candidates', e); }
}

async function renderSnapshots() {
  $('#snapshots-title').innerHTML = `${icon('snapshot')} Snapshots${currentBucket ? ` - ${esc(currentBucket)}` : ''}`;
  if (!currentBucket) { lastSnapshots = []; $('#snapshot-list').innerHTML = '<p class="empty">Pick a bucket.</p>'; return; }
  try {
    const { snapshots } = await api<{ snapshots: Snapshot[] }>(`/api/buckets/${currentBucket}/snapshots`);
    lastSnapshots = snapshots;
    $('#snapshot-list').innerHTML = snapshots.length ? [...snapshots].reverse().map((sn) => `
      <div class="item" data-menu-row="snapshot" data-id="${esc(sn.id)}">
        <span class="rowic">${icon('snapshot')}</span>
        <span class="main"><span class="name">${esc(sn.name || sn.id)}</span>
        <span class="meta">${sn.objects} objects - ${fmtBytes(sn.total_bytes)} - ${when(sn.created)}</span></span>
        <button class="kebab" data-kebab="snapshot" data-id="${esc(sn.id)}" aria-label="Actions for snapshot ${esc(sn.name || sn.id)}">${ICON.kebab}</button>
      </div>`).join('') : '<p class="empty">No snapshots yet.</p>';
    animateIn('#snapshot-list .item');
  } catch (e) { panelError('#snapshot-list', e); }
}

async function renderAdminKeyStatus() {
  try {
    const st = await api('/api/admin/key-status');
    $('#admin-key-status').textContent =
      `Admin key: generation ${st.generation}${st.flagged ? ' · FLAGGED (rotation unlocked)' : ' · not flagged'}${st.rotated ? ` · last rotated ${new Date(st.rotated * 1000).toLocaleString()}` : ''}`;
    ($('#rotate-admin-key') as HTMLButtonElement).disabled = !st.flagged;
    ($('#flag-admin-key') as HTMLButtonElement).innerHTML = `${icon('flag')} ${st.flagged ? 'Unflag admin key' : 'Flag admin key'}`;
    ($('#flag-admin-key') as HTMLElement).dataset.flagged = st.flagged ? '1' : '';
    const alertCard = document.getElementById('admin-flag-alert');
    if (alertCard) {
      alertCard.hidden = !st.flagged;
      if (st.flagged && !sessionStorage.getItem('tb_flag_prompt_admin')) {
        sessionStorage.setItem('tb_flag_prompt_admin', '1');
        alertCard.classList.add('flash');
        setTimeout(() => alertCard.classList.remove('flash'), 1800);
      }
    }
  } catch { /* older backend: leave hint */ }
}

async function renderKeys() {
  const { keys } = await api<{ keys: AccessKey[] }>('/api/keys');
  lastKeys = keys;
  const flaggedKeys = keys.filter((k) => k.flagged);
  const alertCard = document.getElementById('flagged-keys-alert');
  if (alertCard) {
    alertCard.hidden = !flaggedKeys.length;
    const txt = document.getElementById('flagged-keys-text');
    if (txt && flaggedKeys.length)
      txt.textContent = `${flaggedKeys.length} flagged access key(s): ${flaggedKeys.map((k) => k.id).join(', ')}. Flagged keys were shown or shared - rotate them from the row menu.`;
  }
  $('#key-list').innerHTML = keys.length ? keys.map((k) => `
    <div class="item" data-menu-row="key" data-id="${esc(k.id)}"
      data-search="${esc((k.id + ' ' + k.bucket + ' ' + k.permission + (k.flagged ? ' flagged' : ' active')).toLowerCase())}">
      <span class="rowic ${k.flagged ? 'amber' : 'green'}">${icon('keys')}</span>
      <span class="main"><span class="name mono">${esc(k.id)}</span>
      <span class="meta">${esc(k.bucket)} - ${esc(k.permission)} - gen ${k.generation || 1} - ${k.requests || 0} requests${k.quota_bytes ? ` - quota ${fmtBytes(k.quota_bytes)}` : ' - no quota'}</span></span>
      <span class="badge ${k.flagged ? 'flag' : 'pub'}">${k.flagged ? 'Flagged' : 'Active'}</span>
      <button class="kebab" data-kebab="key" data-id="${esc(k.id)}" aria-label="Actions for key ${esc(k.id)}">${ICON.kebab}</button>
    </div>`).join('') : '<p class="empty">No access keys yet. Generate one below.</p>';
  applySearch('key-search', 'key-list', 'key-count');
  animateIn('#key-list .item');
}

// Generated/rotated key: shown once with an arranged message to forward
// privately (copy / WhatsApp / Telegram / plain .txt). Never stored.
function showKeyBox(o: { title: string; token: string; bucket: string; permission?: string; prefix?: string; expires?: number }) {
  const base = (store.endpoint || DEFAULT_ENDPOINT).replace(/\/$/, '');
  const canRead = o.permission !== 'write';
  const msg = [
    'Hello, your TinyBucket access key is ready.', '',
    `Bucket: ${o.bucket}${o.prefix ? ` / ${o.prefix}` : ' (whole bucket)'}`,
    `Permission: ${o.permission || 'read'}`,
    o.expires ? `Expires: ${new Date(o.expires * 1000).toLocaleDateString()}` : 'Expires: never', '',
    `1. Open ${base}/library/access`,
    '2. Enter this key:', o.token,
    `3. Then open ${base}/library/${encodeURIComponent(o.bucket)}/`, '',
    canRead ? 'You will see the full bucket within this scope, including private files, and can download them.'
            : 'This is a write-only key: you can upload into this scope, but not view or download.',
    'Keep this key private - anyone holding it can use this scope until it expires or is revoked.',
  ].join('\n');
  const box = $('#new-key-box');
  box.innerHTML = `<div class="tokenbox">
    <h3>${esc(o.title)} - copy now, shown once</h3>
    <code class="mono tokenval">${esc(o.token)}</code>
    <div class="row">
      <button id="kb-copy-token">${icon('copy')} Copy token</button>
      <button id="kb-copy-msg">${icon('copy')} Copy message</button>
      <a class="primary-btn" target="_blank" rel="noopener" href="https://wa.me/?text=${encodeURIComponent(msg)}">${icon('chat')} WhatsApp</a>
      <a class="primary-btn" target="_blank" rel="noopener" href="https://t.me/share/url?url=${encodeURIComponent(base + '/library/access')}&text=${encodeURIComponent(msg)}">${icon('send')} Telegram</a>
      <button id="kb-txt">${icon('download')} Plain .txt</button>
      <button id="kb-dismiss">Dismiss</button>
      <span class="hint" id="kb-copied" role="status"></span>
    </div>
    <p class="hint">Copy message / WhatsApp / Telegram / .txt send the arranged message with bucket, steps and key. Only send it privately to the person it is for.</p>
  </div>`;
  const copy = async (text: string, label: string) => {
    try { await navigator.clipboard.writeText(text); $('#kb-copied').textContent = label; }
    catch { $('#kb-copied').textContent = 'Copy failed - select the token above manually.'; }
  };
  $('#kb-copy-token').addEventListener('click', () => void copy(o.token, 'Token copied.'));
  $('#kb-copy-msg').addEventListener('click', () => void copy(msg, 'Message copied.'));
  $('#kb-txt').addEventListener('click', () => {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([msg], { type: 'text/plain' }));
    a.download = `tinybucket-access-${o.bucket}.txt`; a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 4000);
  });
  $('#kb-dismiss').addEventListener('click', () => { box.innerHTML = ''; });
  box.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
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
          <span class="meta">${u.objects} objects - ${fmtBytes(u.bytes)}</span></span>
          <span class="bar"><span style="width:${pct(u.bytes, maxBytes)}%"></span></span>
        </div>`).join('') : '<p class="empty">No buckets yet.</p>')
      + keys.filter((k) => k.quota_bytes > 0).map((k) => {
          const used = usage.find((u) => u.bucket === k.bucket)?.bytes || 0;
          const p = pct(used, k.quota_bytes);
          return `<div class="item col">
            <span class="row-between"><span class="name mono">${esc(k.id)}</span>
            <span class="meta">${esc(k.bucket)} - bucket ${fmtBytes(used)} of ${fmtBytes(k.quota_bytes)} quota (${p}%) - ${k.requests} requests</span></span>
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
      <div class="item"><span class="rowic">${icon('tiers')}</span><span class="main"><span class="name">${esc(t.tier)}</span>
        <span class="meta">${t.objects} objects - ${fmtBytes(t.bytes)}</span></span>
        ${t.tier === 'mega' ? '<span class="badge lock">research only</span>' : ''}</div>`).join('');
    const bs: any[] = data.buckets || [];
    $('#tier-buckets').innerHTML = bs.length ? bs.map((b) => `
      <div class="item"><span class="rowic">${icon('buckets')}</span><span class="main"><span class="name">${esc(b.bucket)}</span>
        <span class="meta">placement ${esc(b.placement)}${b.tier_policy ? ` - policy ${esc(b.tier_policy)}` : ''} - ${b.objects} objects</span></span></div>`).join('') : '';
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
        <span class="meta">logical ${fmtBytes(d.logical_bytes)} - unique ${fmtBytes(d.unique_bytes)} - saved ${fmtBytes(d.saved_bytes)} (${savedPct}%)</span></span>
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
        <td class="mono">${esc(e.path)}</td><td class="mono">${esc(e.key_id || '-')}</td>
        <td class="mono">${esc(e.remote || '-')}</td></tr>`).join('')}</tbody></table>`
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
    text.textContent = `${key} - ${p}% (${fmtBytes(done)} / ${fmtBytes(file.size)})`;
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
$('#refresh-all').addEventListener('click', async () => {
  try { await refresh(); toast('Refreshed'); }
  catch (e) { toast(`Refresh failed: ${(e as Error).message}`, true); }
});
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
    showKeyBox({ title: `Access key for ${currentBucket}`,
      token: k.token || `${k.id}.${k.secret}`, bucket: k.bucket || currentBucket,
      permission: k.permission || String(fd.get('permission')), prefix: k.prefix, expires: k.expires });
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
    <div class="item"><span class="rowic">${icon('objects')}</span><span class="main"><span class="name">${esc(v.key)}</span>
    <span class="meta mono">${esc(v.version_id)} - ${v.delete_marker ? 'delete marker' : fmtBytes(v.size)}</span></span></div>`).join('')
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
    $('#toggle-compression').textContent = compressionOn ? 'On - turn off' : 'Off - turn on';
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
  $('#scrub-result').innerHTML = '<p class="empty">Scrubbing - hash-verifying every version...</p>';
  try {
    const r = await api('/api/admin/scrub', { method: 'POST',
      body: JSON.stringify(currentBucket ? { bucket: currentBucket } : {}) });
    const corrupt: any[] = r.corrupt || [];
    $('#scrub-result').innerHTML = `
      <div class="item"><span class="rowic ${corrupt.length ? 'red' : 'green'}">${icon('shield')}</span><span class="main"><span class="name">Scrub ${corrupt.length ? 'found problems' : 'clean'}</span>
      <span class="meta">${r.ok}/${r.checked} versions verified${currentBucket ? ` in ${esc(currentBucket)}` : ''}</span></span></div>`
      + corrupt.map((c) => `<div class="item"><span class="rowic red">${icon('alert')}</span><span class="main"><span class="name">${esc(c.bucket)}/${esc(c.key)}</span>
        <span class="meta">${esc(c.error || `etag/size mismatch (expected ${fmtBytes(c.expected_size)}, got ${fmtBytes(c.actual_size)})`)}</span></span></div>`).join('');
    toast(corrupt.length ? `Scrub: ${corrupt.length} corrupt` : 'Scrub clean', corrupt.length > 0);
  } catch (e) { panelError('#scrub-result', e); }
});

// Intro animation
anime({ targets: 'header, .panel:not([hidden]) .head, .panel:not([hidden]) .card', translateY: [18, 0], opacity: [0, 1],
  delay: anime.stagger(90), duration: 650, easing: 'easeOutCubic' });
anime({ targets: '.brand-logo', rotate: [-2, 2], duration: 2200,
  direction: 'alternate', loop: true, easing: 'easeInOutSine' });
$('#flag-admin-key').addEventListener('click', async () => {
  const flagged = ($('#flag-admin-key') as HTMLElement).dataset.flagged === '1';
  await api('/api/admin/flag-key', { method: 'POST', body: JSON.stringify({ flagged: !flagged }) });
  toast(flagged ? 'Admin key unflagged' : 'Admin key flagged - rotation unlocked');
  await renderAdminKeyStatus();
});
bindHold($('#rotate-admin-key') as HTMLButtonElement, () => {
  openHarmful('Rotate admin key', async () => {
    const r = await api('/api/admin/rotate-key', { method: 'POST' });
    store.admin = r.admin_key;
    ($('#admin') as HTMLInputElement).value = r.admin_key;
    prompt(`New admin key (generation ${r.generation}) - shown once, old key is dead. It is saved in this browser:`, r.admin_key);
    await renderAdminKeyStatus();
  });
});
function syncLibraryLinks() {
  const base = (store.endpoint || DEFAULT_ENDPOINT).replace(/\/$/, '');
  ($('#open-library') as HTMLAnchorElement).href = `${base}/library`;
  ($('#open-private-access') as HTMLAnchorElement).href = `${base}/library/access`;
  $('#library-urls').textContent = `${base}/library - ${base}/library/access`;
  const ml = document.getElementById('more-library') as HTMLAnchorElement | null;
  if (ml) ml.href = `${base}/library`;
  const mp = document.getElementById('more-private-access') as HTMLAnchorElement | null;
  if (mp) mp.href = `${base}/library/access`;
}

// Tabs: one panel at a time, hash-addressable, selected tab kept in view.
function showTab(name: string) {
  if (name === 'audit') name = 'more';
  const tabs = [...document.querySelectorAll<HTMLElement>('[data-tab]')];
  if (!tabs.some((t) => t.dataset.tab === name)) name = 'overview';
  tabs.forEach((t) => {
    const on = t.dataset.tab === name;
    t.classList.toggle('active', on);
    t.setAttribute('aria-selected', String(on));
  });
  document.querySelectorAll<HTMLElement>('[data-panel]').forEach((panel) => {
    panel.hidden = panel.dataset.panel !== name;
  });
  history.replaceState(null, '', `#${name}`);
  window.scrollTo(0, 0);
}
document.querySelectorAll<HTMLElement>('[data-tab]').forEach((t) =>
  t.addEventListener('click', () => showTab(t.dataset.tab!)));
showTab(location.hash.replace('#', '') || 'overview');
syncLibraryLinks();
$('#endpoint').addEventListener('change', syncLibraryLinks);
if (store.endpoint && store.admin) $('#connect').dispatchEvent(new Event('click'));
