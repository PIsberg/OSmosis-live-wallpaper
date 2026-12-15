// OSmosis frontend: the culture.
//
//   process        -> cell (area ~ working set, hue = app lineage, nucleus glow = CPU,
//                     membrane wobble = context switches, granules = threads, lit = running)
//   small process  -> plankton orbiting its nearest cell ancestor
//   process tree   -> elastic tethers;  spawn = mitosis;  exit = membrane rupture
//   CPU cores      -> the heart: one petal per core; beat rate = context switches/s
//   CPU per process-> ATP particles streaming from the heart; hot cells drift toward it
//   disk IO        -> sediment bed: reads rise as bubbles, writes sink; hard faults = red vesicles
//   TCP            -> filaments to spores on the rim (placed by IP /16); loopback = cell-to-cell synapse
//   RAM / commit   -> how crowded the medium is / amber glow at the edges
import { createRenderer } from './gl.js';

const params = new URLSearchParams(location.search);
const TOKEN = params.get('t') || '';
const FPS_MAX = Math.max(5, +(params.get('fps') || 30));
const FPS_CALM = Math.min(FPS_MAX, 15);
const DPR = Math.min(window.devicePixelRatio || 1, +(params.get('dpr') || 1));
const TAU = Math.PI * 2;
const SHELL = new Set(['system', 'smss.exe', 'csrss.exe', 'wininit.exe', 'winlogon.exe', 'services.exe', 'svchost.exe',
  'explorer.exe', 'userinit.exe', 'sihost.exe', 'init', 'systemd', 'launchd', 'kthreadd', 'gnome-shell', 'plasmashell', 'kwin_wayland']);
const SYM = { left: '←', right: '→', times: '×', ell: '…', gt: '›', dot: '·', down: '↓', up: '↑' };

const glCanvas = document.getElementById('gl');
const ui = document.getElementById('ui');
const ctx = ui.getContext('2d');
let R;
try { R = createRenderer(glCanvas); } catch (e) { document.body.innerHTML = '<pre style="color:#f88;padding:2em"></pre>'; document.body.firstChild.textContent = e.message; throw e; }

let W = 1, H = 1;
const world = {
  host: null, connected: false, caps: {},
  procs: new Map(), conns: new Map(), spores: new Map(), children: new Map(),
  cores: new Float32Array(64), coresT: new Float32Array(64), ncores: 0,
  sys: { cpu: 0, mem: 0, memTotal: 1, commit: 0, commitLimit: 1, cs: 0, pf: 0, hf: 0, ioR: 0, ioW: 0, rx: 0, tx: 0, selfMs: 0, procs: 0, conns: 0 },
  sysS: { cpu: 0, io: 0, commit: 0, cs: 0 },
  heart: { x: 0, y: 0, R: 40, phase: 0, beat: 0, hover: 0 },
  rings: [], labels: [], ticker: [],
  hover: null, pinned: new Set(), drag: null,
  lastEventAt: 0, fps: 0, hostVis: 'visible', showHud: true, showHelp: false,
  dx: new Map(), dxList: [], info: new Map(), search: null, searchOpen: false,
};
// The doctor's conditions (src/diagnose.rs): infection colour and a short name.
const DX = {
  leak: { col: [0.85, 0.35, 1.0], name: 'leak' },
  hog: { col: [1.0, 0.5, 0.15], name: 'CPU hog' },
  thrash: { col: [1.0, 0.18, 0.22], name: 'thrashing' },
  spawner: { col: [0.75, 1.0, 0.25], name: 'spawn storm' },
  chatty: { col: [0.3, 0.65, 1.0], name: 'connection burst' },
};
const rgba = (c, a) => `rgba(${Math.round(c[0] * 255)},${Math.round(c[1] * 255)},${Math.round(c[2] * 255)},${a})`;
const api = (path) => path + (path.includes('?') ? '&' : '?') + 't=' + encodeURIComponent(TOKEN);
// Icons and paths come from the real machine; a mock world's pids would match unrelated processes.
const realPids = () => world.caps.provider && world.caps.provider !== 'mock';
const sedH = () => Math.max(26, H * 0.045);

// ------------------------------------------------------------------ helpers
function hashStr(s) { let h = 2166136261 >>> 0; for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); } return h >>> 0; }
function hash01(n) { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); }
function hsv(h, s, v) { const f = n => { const k = (n + h * 6) % 6; return v - v * s * Math.max(0, Math.min(k, 4 - k, 1)); }; return [f(5), f(3), f(1)]; }
function fmtBytes(b) { if (b < 1024) return b.toFixed(0) + ' B'; const u = ['KB', 'MB', 'GB', 'TB']; let i = -1; do { b /= 1024; i++; } while (b >= 1024 && i < 3); return b.toFixed(b < 10 ? 1 : 0) + ' ' + u[i]; }
function fmtRate(b) { return fmtBytes(b) + '/s'; }
function fmtNum(n) { return n >= 1e6 ? (n / 1e6).toFixed(1) + 'M' : n >= 1e3 ? (n / 1e3).toFixed(1) + 'k' : n.toFixed(0); }
const now = () => performance.now() / 1000;
const ease = (k, dt) => 1 - Math.exp(-k * dt);

// ------------------------------------------------------------------ connection
let ws, retry = 0;
function connect() {
  ws = new WebSocket(`ws://${location.host}/ws?t=${encodeURIComponent(TOKEN)}`);
  ws.onopen = () => { world.connected = true; retry = 0; lastVis = null; reportVisibility(); };
  ws.onclose = () => { world.connected = false; setTimeout(connect, Math.min(5000, 500 * ++retry)); };
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.type !== 'ev') replay.live[msg.type] = msg;   // the latest live state, for leaving a replay
    if (replay.on && msg.type !== 'hello') return;
    dispatch(msg);
  };
}
function dispatch(msg) {
  switch (msg.type) {
    case 'hello': onHello(msg); break;
    case 'tick': onTick(msg); break;
    case 'procs': onProcs(msg.rows, msg.dx || []); break;
    case 'conns': onConns(msg.rows); break;
    case 'ev': onEvents(msg.ev); break;
  }
}

// ------------------------------------------------------------------ on-demand details: icons, paths
const fetchQ = [];
let fetching = 0;
function enqueue(job) { fetchQ.push(job); pump(); }
function pump() {
  while (fetching < 4 && fetchQ.length) {
    const job = fetchQ.shift();
    fetching++;
    job().catch(() => {}).finally(() => { fetching--; pump(); });
  }
}
function wantIcon(p) {
  if (p.icon !== undefined || !realPids()) return;
  p.icon = null;
  enqueue(async () => {
    const r = await fetch(api('/icon/' + p.pid));
    const side = +r.headers.get('x-icon-side');
    if (r.status !== 200 || !side) return;
    const px = new Uint8ClampedArray(await r.arrayBuffer());
    if (px.length === side * side * 4) p.icon = await createImageBitmap(new ImageData(px, side, side));
  });
}
function wantInfo(p) {
  if (world.info.has(p.id) || !realPids()) return;
  world.info.set(p.id, null);
  enqueue(async () => {
    const r = await fetch(api('/info/' + p.pid));
    if (r.status === 200) world.info.set(p.id, await r.json());
  });
}

function onHello(h) {
  const fresh = world.host && world.host.self_pid !== h.self_pid;
  world.host = h; world.caps = h.caps; world.ncores = Math.min(64, h.cores);
  if (fresh) { world.procs.clear(); world.conns.clear(); world.spores.clear(); }
}

function onTick(t) {
  const s = world.sys;
  for (let i = 0; i < Math.min(64, t.cores.length); i++) world.coresT[i] = t.cores[i];
  world.ncores = Math.min(64, t.cores.length) || world.ncores;
  Object.assign(s, { cpu: t.cpu, mem: t.mem_used, memTotal: t.mem_total || 1, commit: t.commit, commitLimit: t.commit_limit || 1,
    cs: t.cs, pf: t.pf, hf: t.hf, ioR: t.io_r, ioW: t.io_w, rx: t.rx, tx: t.tx, selfMs: t.self_ms, procs: t.procs, conns: t.conns });
}

// ------------------------------------------------------------------ processes
function lineageKey(p) {
  let cur = p, guard = 0;
  while (guard++ < 40) {
    const par = world.procs.get(cur.parent);
    if (!par || SHELL.has(par.name.toLowerCase())) break;
    cur = par;
  }
  return cur.name.toLowerCase();
}

function cellAncestor(p) {
  let cur = world.procs.get(p.parent), guard = 0;
  while (cur && guard++ < 40) { if (cur.cell && !cur.dying) return cur; cur = world.procs.get(cur.parent); }
  return null;
}

function onProcs(rows, dx) {
  const t = now();
  world.dx.clear();
  for (const f of dx) { if (!world.dx.has(f.id)) world.dx.set(f.id, []); world.dx.get(f.id).push(f); }
  world.dxList = dx;
  const initial = world.procs.size === 0;
  const seen = new Set();
  const fresh = [];
  for (const r of rows) {
    const [id, parent, pid, name, wsz, cpu, threads, running, cs, ior, iow, hf, priv] = r;
    seen.add(id);
    let p = world.procs.get(id);
    if (!p) {
      p = { id, x: NaN, y: NaN, vx: 0, vy: 0, r: 0, tr: 0, dcpu: 0, dwob: 0, seed: hash01(id * 7.13 + pid),
        born: t + (initial ? Math.random() * 2.5 : Math.random() * 0.9), dying: 0, cell: false, hue: 0,
        orbitA: Math.random() * TAU, orbitS: (0.12 + Math.random() * 0.3) * (Math.random() < 0.5 ? -1 : 1), orbitD: Math.random(),
        atpAcc: 0, ioAcc: 0, hfAcc: 0, firstSeen: t };
      world.procs.set(id, p);
      fresh.push(p);
    }
    Object.assign(p, { parent, pid, name, ws: wsz, cpu, threads, running, cs, ior, iow, hf, priv });
  }
  for (const p of world.procs.values()) if (!seen.has(p.id) && !p.dying) p.dying = t + Math.random() * 0.6;

  // derived: children, hue, size, cell vs plankton
  world.children.clear();
  for (const p of world.procs.values()) {
    if (p.dying) continue;
    if (!world.children.has(p.parent)) world.children.set(p.parent, []);
    world.children.get(p.parent).push(p);
  }
  const area = (W * H * 0.4) / Math.max(1, world.sys.memTotal > 1 ? world.sys.memTotal : (world.host?.mem_total || 1));
  const alive = [...world.procs.values()].filter(p => !p.dying);
  for (const p of alive) {
    p.hue = (hashStr(lineageKey(p)) % 1000) / 1000;
    p.tr = Math.max(2.5, Math.sqrt(p.ws * area / Math.PI));
  }
  alive.sort((a, b) => b.tr - a.tr);
  alive.forEach((p, i) => { p.cell = i < 150 && (p.cell ? p.tr >= 8.5 : p.tr >= 10.5); if (p.cell && p.tr >= 16) wantIcon(p); });

  // newborns start inside their parent (mitosis) or, at first load, scattered around the heart
  for (const p of fresh) {
    const par = world.procs.get(p.parent);
    if (!initial && par && isFinite(par.x)) {
      const a = Math.random() * TAU;
      p.x = par.x + Math.cos(a) * par.r * 0.4; p.y = par.y + Math.sin(a) * par.r * 0.4;
      p.vx = Math.cos(a) * 120; p.vy = Math.sin(a) * 120;
      p.spawned = true;
    } else {
      const a = Math.random() * TAU, d = Math.min(W, H) * (0.22 + Math.random() * 0.25);
      p.x = world.heart.x + Math.cos(a) * d * 1.3; p.y = world.heart.y + Math.sin(a) * d;
    }
  }
  if (initial) { for (const p of alive) p.r = p.tr; for (let i = 0; i < 160; i++) physics(1 / 30, true); for (const p of alive) p.r = 0; }
}

function onConns(rows) {
  const t = now();
  const initial = world.conns.size === 0;
  const seen = new Set();
  for (const r of rows) {
    const [id, ip, port, lport, peer, host] = r;
    const key = id + '|' + ip + '|' + port + '|' + lport;
    seen.add(key);
    let c = world.conns.get(key);
    if (!c) {
      c = { key, id, ip, port, lport, peer, grow: 0, born: t + Math.random() * (initial ? 2.5 : 0.6), closing: 0, curv: (Math.random() - 0.5) * 0.35 };
      if (!peer) { c.spore = spore(ip, host); c.spore.count++; if (!c.spore.port) c.spore.port = port; }
      world.conns.set(key, c);
      if (!initial) c.announce = true;
    }
    if (c.spore && host && c.spore.host !== host) {   // a name arrived later: drift to its organisation's place
      c.spore.host = host;
      const p = sporePos(ip, host); c.spore.tx = p.x; c.spore.ty = p.y;
    }
  }
  for (const c of world.conns.values()) if (!seen.has(c.key) && !c.closing) c.closing = t;
}

function prefix(ip) {
  if (ip.includes(':')) return ip.split(':').slice(0, 2).join(':');
  return ip.split('.').slice(0, 2).join('.');
}

// The registrable domain (same rule as org_domain in src/telemetry/windows/dns.rs).
function orgDomain(host) {
  const l = host.toLowerCase().replace(/\.$/, '').split('.').filter(Boolean);
  if (l.length <= 2) return l.join('.');
  const short = l[l.length - 1].length === 2 && ['co', 'com', 'net', 'org', 'ac', 'gov', 'edu', 'ne', 'or'].includes(l[l.length - 2]);
  return l.slice(short ? -3 : -2).join('.');
}

// Spores sit on the left, top and right rim; one organisation (or, without a name, one /16 or
// IPv6 /32) clusters in one place.
function sporePos(ip, host) {
  const h = hashStr(host ? orgDomain(host) : prefix(ip)), h2 = hashStr(ip);
  // left edge (bottom to below the HUD), top edge (right of the HUD), right edge (top to bottom)
  const bottom = H - sedH() - 60, Ll = Math.max(10, bottom - 210), Lt = Math.max(10, W - 390), Lr = Math.max(10, bottom - 50);
  const total = Ll + Lt + Lr;
  let u = (((h % 10007) / 10007 + ((h2 % 997) / 997 - 0.5) * 0.025) % 1 + 1) % 1 * total;
  const inset = 16 + (h2 >>> 12) % 22;
  if (u < Ll) return { x: inset, y: bottom - u };
  u -= Ll;
  if (u < Lt) return { x: 340 + u, y: inset };
  u -= Lt;
  return { x: W - inset, y: 50 + u };
}

function spore(ip, host) {
  let s = world.spores.get(ip);
  if (!s) { const p = sporePos(ip, host); s = { ip, host, x: p.x, y: p.y, tx: p.x, ty: p.y, count: 0, flash: 0, seed: Math.random() }; world.spores.set(ip, s); }
  return s;
}

function portColor(port, loop) {
  if (loop) return [0.75, 1.0, 1.0];
  if (port === 443) return [0.35, 1.0, 0.75];
  if (port === 80) return [1.0, 0.85, 0.35];
  if (port === 53) return [0.55, 0.7, 1.0];
  return [0.8, 0.5, 1.0];
}

function onEvents(evs) {
  const t = now();
  world.lastEventAt = t;
  for (const e of evs) {
    let text;
    if (e.k === 'spawn') {
      const par = world.procs.get(e.parent);
      text = '+ ' + e.name + (par ? '  ' + SYM.left + ' ' + par.name : '');
    } else if (e.k === 'exit') text = SYM.times + ' ' + e.name;
    else if (e.k === 'open') { const p = world.procs.get(e.id); text = SYM.right + ' ' + (p ? p.name : '?') + '  ' + (e.host || e.ip) + ':' + e.port; }
    else if (e.k === 'diag') {
      text = '! ' + e.name + '  ' + e.detail;
      world.labels.push({ text: DX[e.kind].name, id: e.id, t0: t, dur: 6, col: DX[e.kind].col });
      const p = world.procs.get(e.id);
      if (p && isFinite(p.x)) world.rings.push({ x: p.x, y: p.y, t0: t, dur: 1.6, r0: Math.max(p.r, 6), r1: Math.max(p.r, 6) + 140, w: 4, col: [...DX[e.kind].col, 0.9] });
    } else if (e.k === 'heal') text = SYM.dot + ' ' + e.name + '  recovered (' + DX[e.kind].name + ')';
    else continue;
    world.ticker.push({ text, t, k: e.k, col: DX[e.kind]?.col });
  }
  if (world.ticker.length > 40) world.ticker.splice(0, world.ticker.length - 40);
}

// ------------------------------------------------------------------ particles (CPU side, cheap)
const parts = [];
const MAXP = 5000;
function emit(p) { if (parts.length < MAXP) parts.push(p); }

function emitDebris(p) {
  const par = world.procs.get(p.parent);
  const toParent = par && isFinite(par.x);
  const [r, g, b] = hsv(p.hue, 0.5, 1);
  for (let i = 0; i < 22; i++) {
    const a = Math.random() * TAU, sp = p.r * (1.2 + Math.random() * 1.2);
    emit({ t0: now(), dur: 1.4 + Math.random() * 0.8, sx: p.x + Math.cos(a) * p.r, sy: p.y + Math.sin(a) * p.r,
      cx: p.x + Math.cos(a) * sp * 1.6, cy: p.y + Math.sin(a) * sp * 1.6,
      tx: toParent ? null : p.x + Math.cos(a) * sp * 2.2, ty: toParent ? null : p.y + Math.sin(a) * sp * 2.2,
      tid: toParent ? par.id : 0, size: 2 + Math.random() * 2, col: [r, g, b, 0.9] });
  }
}

function particlesUpdate(t) {
  let j = 0;
  for (let i = 0; i < parts.length; i++) {
    const q = parts[i];
    const u = (t - q.t0) / q.dur;
    if (u >= 1) continue;
    let tx = q.tx, ty = q.ty;
    if (q.tid) { const tp = world.procs.get(q.tid); if (tp && isFinite(tp.x)) { tx = tp.x; ty = tp.y; } }
    if (tx == null) { tx = q.cx; ty = q.cy; }
    const iu = 1 - u;
    q.x = iu * iu * q.sx + 2 * iu * u * q.cx + u * u * tx;
    q.y = iu * iu * q.sy + 2 * iu * u * q.cy + u * u * ty;
    q.u = u;
    parts[j++] = q;
  }
  parts.length = j;
}

// ------------------------------------------------------------------ simulation
function physics(dt, settling) {
  const t = now();
  const hx = world.heart.x, hy = world.heart.y, hr = world.heart.R * 1.35;
  const minD = Math.min(W, H);
  const cells = [];
  for (const p of world.procs.values()) if (p.cell && !p.dying && isFinite(p.x) && (settling || t >= p.born)) cells.push(p);
  for (const c of cells) {
    let fx = 0, fy = 0;
    const par = cellAncestor(c);
    if (par) {
      const dx = par.x - c.x, dy = par.y - c.y, d = Math.hypot(dx, dy) + 1e-3;
      const rest = par.r + c.r + 14 + 26 * c.seed;
      const k = (d - rest) * 0.8;
      fx += dx / d * k; fy += dy / d * k;
    } else {
      const dx = c.x - hx, dy = (c.y - hy) * 1.35, d = Math.hypot(dx, dy) + 1e-3;
      const ring = minD * (0.30 + 0.16 * c.seed);
      const k = (ring - d) * 0.6;
      fx += dx / d * k; fy += dy / d * k;
    }
    // chemotaxis: CPU-hungry cells are drawn toward the heart
    const dxh = hx - c.x, dyh = hy - c.y, dh = Math.hypot(dxh, dyh) + 1e-3;
    const pull = Math.min(1, c.dcpu * 8) * 90;
    fx += dxh / dh * pull; fy += dyh / dh * pull;
    fx += (Math.random() - 0.5) * 30; fy += (Math.random() - 0.5) * 30; // brownian motion
    c.vx = (c.vx + fx * dt) * Math.exp(-2.2 * dt);
    c.vy = (c.vy + fy * dt) * Math.exp(-2.2 * dt);
    const sp = Math.hypot(c.vx, c.vy);
    if (sp > 400) { c.vx *= 400 / sp; c.vy *= 400 / sp; }
    if (world.drag && world.drag.p === c) continue;
    c.x += c.vx * dt; c.y += c.vy * dt;
  }
  // collisions (position based, lighter cells move more); three relaxation passes
  for (let pass = 0; pass < 3; pass++) for (let i = 0; i < cells.length; i++) {
    const a = cells[i];
    for (let j = i + 1; j < cells.length; j++) {
      const b = cells[j];
      const dx = b.x - a.x, dy = b.y - a.y;
      const md = a.r + b.r + 5;
      const d2 = dx * dx + dy * dy;
      if (d2 >= md * md) continue;
      const d = Math.sqrt(d2) + 1e-3, push = (md - d) * 0.5;
      const wa = b.r * b.r / (a.r * a.r + b.r * b.r + 1e-3), wb = 1 - wa;
      a.x -= dx / d * push * wa; a.y -= dy / d * push * wa;
      b.x += dx / d * push * wb; b.y += dy / d * push * wb;
    }
  }
  // keep out of the heart and inside the dish
  const bottom = H - sedH() - 6;
  for (const c of cells) {
    const dx = c.x - hx, dy = c.y - hy, d = Math.hypot(dx, dy) + 1e-3, md = hr + c.r;
    if (d < md) { c.x = hx + dx / d * md; c.y = hy + dy / d * md; }
    const m = c.r + 26;
    if (c.x < m) { c.x = m; c.vx = Math.abs(c.vx); }
    if (c.x > W - m) { c.x = W - m; c.vx = -Math.abs(c.vx); }
    if (c.y < m) { c.y = m; c.vy = Math.abs(c.vy); }
    if (c.y > bottom - c.r) { c.y = bottom - c.r; c.vy = -Math.abs(c.vy); }
  }
}

function step(dt) {
  const t = now();
  const s = world.sys, ss = world.sysS;
  for (let i = 0; i < world.ncores; i++) world.cores[i] += (world.coresT[i] - world.cores[i]) * ease(6, dt);
  ss.cpu += (s.cpu - ss.cpu) * ease(3, dt);
  ss.io += (Math.min(1, Math.log10(1 + (s.ioR + s.ioW) / 65536) / 3) - ss.io) * ease(2, dt);
  ss.commit += (Math.max(0, (s.commit / s.commitLimit - 0.75) / 0.25) - ss.commit) * ease(1, dt);
  ss.cs += (s.cs - ss.cs) * ease(1, dt);

  // heart: beat rate grows with the log of context switches per second (lub-dub)
  const h = world.heart;
  const bpm = 42 + 14 * Math.max(0, Math.log10(1 + ss.cs) - 2);
  h.phase += dt * bpm / 60;
  const ph = h.phase % 1;
  h.beat = Math.exp(-ph * 9) + (ph > 0.18 ? 0.45 * Math.exp(-(ph - 0.18) * 11) : 0);

  for (const p of world.procs.values()) {
    if (t < p.born) continue;
    p.r += (p.tr - p.r) * ease(p.spawned ? 2.5 : 3.5, dt);
    p.dcpu += (p.cpu - p.dcpu) * ease(3, dt);
    p.dwob += (Math.min(1, Math.log10(1 + p.cs) / 4.5) - p.dwob) * ease(2, dt);
    if (p.dying && t >= p.dying && !p.burst) {
      p.burst = true;
      if (p.cell) emitDebris(p);
      if (t - p.firstSeen < 2.5) world.rings.push({ x: p.x, y: p.y, t0: t, dur: 0.6, r0: 2, r1: 30, w: 2, col: [1, 0.9, 0.5, 0.8] });
    }
    if (p.spawned && !p.ringed) {
      p.ringed = true;
      const par = world.procs.get(p.parent);
      if (par && isFinite(par.x)) {
        world.rings.push({ x: par.x, y: par.y, t0: t, dur: 1.1, r0: par.r, r1: par.r + 90, w: 3, col: [...hsv(par.hue, 0.4, 1), 0.7] });
        for (const c of world.procs.values()) {
          if (!c.cell || c === par) continue;
          const dx = c.x - par.x, dy = c.y - par.y, d = Math.hypot(dx, dy) + 1e-3;
          if (d < 220) { c.vx += dx / d * 140 * (1 - d / 220); c.vy += dy / d * 140 * (1 - d / 220); }
        }
      }
      world.labels.push({ text: '+ ' + p.name, id: p.id, t0: t, dur: 2.6 });
    }
  }
  for (const [id, p] of world.procs) if (p.dying && t > p.dying + 1.4) world.procs.delete(id);

  physics(dt, false);

  // plankton orbit their nearest cell ancestor, or drift in a slow ring around the heart
  for (const p of world.procs.values()) {
    if (p.cell || t < p.born) continue;
    p.orbitA += p.orbitS * dt * (p.dying ? 3 : 1);
    const host = cellAncestor(p);
    let cx, cy, rr;
    if (host) { cx = host.x; cy = host.y; rr = host.r + 7 + p.orbitD * (12 + host.r * 0.35); }
    else { cx = world.heart.x; cy = world.heart.y; rr = world.heart.R * (1.75 + p.orbitD * 0.9); }
    const tx = cx + Math.cos(p.orbitA) * rr, ty = cy + Math.sin(p.orbitA) * rr * (host ? 1 : 0.8);
    if (!isFinite(p.x)) { p.x = tx; p.y = ty; }
    p.x += (tx - p.x) * ease(4, dt); p.y += (ty - p.y) * ease(4, dt);
  }

  // emission
  const bottomY = H - sedH();
  for (const p of world.procs.values()) {
    if (t < p.born || p.dying || !isFinite(p.x)) continue;
    p.atpAcc += Math.min(60, p.dcpu * 180) * dt;   // ATP: rate ~ this process's share of the machine
    while (p.atpAcc >= 1) {
      p.atpAcc -= 1;
      const a = Math.random() * TAU;
      const sx = world.heart.x + Math.cos(a) * world.heart.R * 0.35, sy = world.heart.y + Math.sin(a) * world.heart.R * 0.35;
      const mx = (sx + p.x) / 2 + (Math.random() - 0.5) * 120, my = (sy + p.y) / 2 + (Math.random() - 0.5) * 120;
      emit({ t0: t, dur: 0.9 + Math.random() * 0.6, sx, sy, cx: mx, cy: my, tid: p.id, size: 2.2, col: [1.0, 0.78, 0.32, 0.9] });
    }
    const io = p.ior + p.iow;   // disk: reads rise from the sediment into the cell, writes sink from it
    if (io > 4096) {
      p.ioAcc += Math.min(14, Math.log2(1 + io / 65536) * 1.6) * dt;
      while (p.ioAcc >= 1) {
        p.ioAcc -= 1;
        const read = Math.random() < p.ior / io;
        const gx = p.x + (Math.random() - 0.5) * 80;
        if (read) emit({ t0: t, dur: 1.6 + Math.random(), sx: gx, sy: bottomY, cx: gx + (Math.random() - 0.5) * 60, cy: (bottomY + p.y) / 2, tid: p.id, size: 2.6, col: [0.55, 0.8, 1.0, 0.75] });
        else emit({ t0: t, dur: 1.8 + Math.random(), sx: p.x, sy: p.y + p.r, cx: gx, cy: (bottomY + p.y) / 2, tx: gx + (Math.random() - 0.5) * 40, ty: bottomY + 4, size: 2.6, col: [1.0, 0.62, 0.3, 0.75] });
      }
    }
    if (p.hf > 0.5) {   // hard page faults: red vesicles hauled up from the backing store
      p.hfAcc += Math.min(10, p.hf * 0.5) * dt;
      while (p.hfAcc >= 1) {
        p.hfAcc -= 1;
        const gx = p.x + (Math.random() - 0.5) * 50;
        emit({ t0: t, dur: 1.3, sx: gx, sy: bottomY + 2, cx: gx, cy: (bottomY + p.y) / 2, tid: p.id, size: 3.6, col: [1.0, 0.18, 0.25, 0.95] });
      }
    }
  }
  particlesUpdate(t);

  for (const [k, c] of world.conns) {
    if (t < c.born) continue;
    if (c.closing) { c.grow -= dt * 1.8; if (c.grow <= 0) { if (c.spore) c.spore.count--; world.conns.delete(k); } }
    else c.grow = Math.min(1, c.grow + dt * 1.6);
    if (c.announce && c.grow > 0.6) {
      c.announce = false;
      if (c.spore) {
        c.spore.flash = t; c.spore.labelUntil = t + 3; c.spore.port = c.port;
        world.rings.push({ x: c.spore.x, y: c.spore.y, t0: t, dur: 0.9, r0: 3, r1: 36, w: 2, col: [...portColor(c.port), 0.9] });
      }
    }
  }
  for (const [ip, s] of world.spores) if (s.count <= 0 && t - s.flash > 4) world.spores.delete(ip);
  for (const s of world.spores.values()) { s.x += (s.tx - s.x) * ease(1.5, dt); s.y += (s.ty - s.y) * ease(1.5, dt); }
  world.rings = world.rings.filter(r => t - r.t0 < r.dur);
  world.labels = world.labels.filter(l => t - l.t0 < l.dur);
}

// ------------------------------------------------------------------ rewind: the daemon keeps 10 minutes
const SPAN_MS = 10 * 60 * 1000;
const hist = { frames: [], bytes: 0, fetchedAt: -1e9, busy: false };
async function fetchHistory() {
  if (hist.busy) return;
  hist.busy = true; hist.fetchedAt = now();
  try { const r = await fetch(api('/history')); if (r.ok) { const j = await r.json(); hist.frames = j.frames; hist.bytes = j.bytes; } } catch { /* daemon restarting */ }
  hist.busy = false;
}
const replay = { on: false, t: 0, end: 0, speed: 4, queue: [], loadedTo: 0, loading: false, live: {} };
function resetWorld() {
  world.procs.clear(); world.conns.clear(); world.spores.clear(); world.children.clear(); world.dx.clear();
  world.dxList = []; world.rings = []; world.labels = []; world.ticker = []; parts.length = 0; world.hover = null;
}
async function loadMore() {
  if (replay.loading || replay.loadedTo >= replay.end) return;
  replay.loading = true;
  const from = replay.loadedTo, to = Math.min(replay.end, from + 30000);   // 30 s of frames per request
  try {
    const r = await fetch(api(`/history/frames?from=${from}&to=${to}`));
    const frames = await r.json();
    if (replay.on) { replay.queue.push(...frames.filter(f => f.t >= from && f.t > (replay.queue.at(-1)?.t ?? -1))); replay.loadedTo = to + 0.001; }
  } catch { stopReplay(); }
  replay.loading = false;
}
function startReplay(tMs) {
  replay.on = true; replay.t = tMs; replay.loadedTo = tMs; replay.queue = [];
  replay.end = hist.frames.length ? hist.frames[hist.frames.length - 1][0] : tMs;
  resetWorld();
  loadMore();
}
function stopReplay() {
  if (!replay.on) return;
  replay.on = false; replay.queue = [];
  resetWorld();
  for (const k of ['tick', 'procs', 'conns']) if (replay.live[k]) dispatch(replay.live[k]);
}
function replayStep(dt) {
  if (!replay.on) return;
  replay.t += dt * 1000 * replay.speed;
  while (replay.queue.length && replay.queue[0].t <= replay.t) {
    const f = replay.queue.shift();
    if (f.tick) onTick(f.tick);
    onProcs(f.procs.rows, f.procs.dx || []);
    onConns(f.conns.rows);
    if (f.ev) onEvents(f.ev.ev);
  }
  if (replay.loadedTo - replay.t < 12000) loadMore();
  if (replay.t >= replay.end && !replay.queue.length && !replay.loading) stopReplay();
}
const fmtAgo = (ms) => { const s = Math.max(0, Math.round(ms / 1000)); return '-' + Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0'); };

// ------------------------------------------------------------------ interaction
// Clickable overlay regions (doctor panel, timeline), rebuilt by every drawUI.
let uiHits = [];
function uiHitAt(x, y) {
  for (let i = uiHits.length - 1; i >= 0; i--) { const h = uiHits[i]; if (x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h) return h; }
  return null;
}
function lineageSet(p) {
  const s = new Set([p.id]);
  let cur = world.procs.get(p.parent), g = 0;
  while (cur && g++ < 40) { s.add(cur.id); cur = world.procs.get(cur.parent); }
  const stack = [p.id];
  while (stack.length) for (const c of world.children.get(stack.pop()) || []) if (!s.has(c.id)) { s.add(c.id); stack.push(c.id); }
  return s;
}

function pick(x, y) {
  let best = null, bd = Infinity;
  for (const p of world.procs.values()) {
    if (p.dying || !isFinite(p.x) || now() < p.born) continue;
    const d = Math.hypot(p.x - x, p.y - y);
    const hit = p.cell ? p.r : 8;
    if (d < hit && d / hit < bd) { bd = d / hit; best = { kind: 'proc', p }; }
  }
  if (best) return best;
  for (const s of world.spores.values()) if (Math.hypot(s.x - x, s.y - y) < 12) return { kind: 'spore', s };
  if (Math.hypot(world.heart.x - x, world.heart.y - y) < world.heart.R * 1.1) return { kind: 'heart' };
  return null;
}

const pointer = { x: -1, y: -1, vx: 0, vy: 0, lt: 0 };
function pointerMove(x, y) {
  const t = now(), dt = Math.max(1e-3, t - pointer.lt);
  pointer.vx = (x - pointer.x) / dt; pointer.vy = (y - pointer.y) / dt;
  pointer.x = x; pointer.y = y; pointer.lt = t;
  world.uiHover = x < 0 || world.drag ? null : uiHitAt(x, y);
  world.hover = x < 0 ? null : world.uiHover ? (world.uiHover.proc ? { kind: 'proc', p: world.uiHover.proc } : null) : pick(x, y);
  if (world.drag) { const p = world.drag.p; p.x = x; p.y = y; p.vx = 0; p.vy = 0; }
}
function pointerDown(x, y, allowDrag) {
  pointerMove(x, y);
  if (world.uiHover) { world.uiHover.click(x, y); return; }
  const h = world.hover;
  if (h && h.kind === 'proc') {
    if (allowDrag && h.p.cell) world.drag = { p: h.p, x, y };
    else togglePin(h.p);
  } else if (!h) ripple(x, y);
  else if (h.kind === 'heart') world.showHelp = !world.showHelp;
}
function pointerUp(x, y) {
  if (!world.drag) return;
  const d = world.drag; world.drag = null;
  if (Math.hypot(x - d.x, y - d.y) < 4) togglePin(d.p);
  else { d.p.vx = Math.max(-900, Math.min(900, pointer.vx)); d.p.vy = Math.max(-900, Math.min(900, pointer.vy)); }
}
function togglePin(p) { if (world.pinned.has(p.id)) world.pinned.delete(p.id); else world.pinned.add(p.id); }
function ripple(x, y) {
  const t = now();
  world.rings.push({ x, y, t0: t, dur: 1.2, r0: 4, r1: 260, w: 4, col: [0.6, 0.9, 1.0, 0.6] });
  for (const c of world.procs.values()) {
    if (!c.cell) continue;
    const dx = c.x - x, dy = c.y - y, d = Math.hypot(dx, dy) + 1e-3;
    if (d < 320) { c.vx += dx / d * 520 * (1 - d / 320); c.vy += dy / d * 520 * (1 - d / 320); }
  }
}

glCanvas.addEventListener('pointermove', e => pointerMove(e.clientX, e.clientY));
glCanvas.addEventListener('pointerdown', e => { glCanvas.setPointerCapture(e.pointerId); pointerDown(e.clientX, e.clientY, true); });
glCanvas.addEventListener('pointerup', e => pointerUp(e.clientX, e.clientY));
glCanvas.addEventListener('pointerleave', () => { world.hover = null; });
addEventListener('keydown', e => {
  if (world.searchOpen) {   // typing a search: every key goes to it
    if (e.key === 'Escape') { world.searchOpen = false; world.search = null; }
    else if (e.key === 'Enter') world.searchOpen = false;
    else if (e.key === 'Backspace') world.search = world.search.slice(0, -1);
    else if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) world.search += e.key;
    e.preventDefault();
    return;
  }
  if (e.key === 'h') world.showHud = !world.showHud;
  if (e.key === '?') world.showHelp = !world.showHelp;
  if (e.key === '/') { world.searchOpen = true; world.search = ''; e.preventDefault(); }
  if (e.key === 'Escape') { world.pinned.clear(); world.search = null; stopReplay(); }
});

// Wallpaper mode: the desktop host forwards the pointer (icons sit above us) and visibility.
let hostDown = false;
window.__osmosisPointer = (x, y, down) => {
  if (x < 0) { world.hover = null; hostDown = false; return; }
  const k = 1 / (window.devicePixelRatio || 1);
  pointerMove(x * k, y * k);
  if (down && !hostDown) pointerDown(x * k, y * k, false);
  hostDown = down;
};
window.__osmosisHost = (m) => { if (m.vis) { world.hostVis = m.vis; reportVisibility(); kick(); } };

// ------------------------------------------------------------------ render
function render(t) {
  const B = R.B;
  const s = world.sys, ss = world.sysS;
  const hov = world.hover && world.hover.kind === 'proc' ? world.hover.p : null;
  let focus = null;
  if (hov) focus = lineageSet(hov);
  if (world.pinned.size) { focus = focus || new Set(); for (const id of world.pinned) { const p = world.procs.get(id); if (p) for (const x of lineageSet(p)) focus.add(x); } }
  if (world.search) {
    focus = focus || new Set();
    const q = world.search.toLowerCase();
    for (const p of world.procs.values()) {
      const inf = world.info.get(p.id);
      if (p.name.toLowerCase().includes(q) || (inf && (inf.desc + ' ' + inf.path).toLowerCase().includes(q))) focus.add(p.id);
    }
  }
  const infection = (p) => {
    const f = world.dx.get(p.id);
    if (!f) return null;
    const top = f.reduce((a, b) => (b.severity > a.severity ? b : a));
    return { col: DX[top.kind].col, sev: top.severity };
  };
  const fever = Math.max(0, Math.min(1, (ss.cpu - 0.8) / 0.15));
  const bright = (p) => (focus && !focus.has(p.id) ? 0.28 : 1.0);

  B.cells.reset(); B.ribs.reset(); B.trailPts.reset(); B.mainPts.reset(); B.rings.reset();

  for (const p of world.procs.values()) {
    if (t < p.born || !isFinite(p.x)) continue;
    if (p.cell) {
      if (p.dying && t < p.dying) { /* still alive on screen */ }
      const life = p.dying && t >= p.dying ? -Math.min(1, (t - p.dying) / 1.2) : Math.max(0, 1 - (t - p.born) / 1.5);
      const flags = (world.host && p.pid === world.host.self_pid ? 1 : 0) + (world.pinned.has(p.id) ? 2 : 0);
      const thr = Math.min(1, Math.log2(1 + p.threads) / 7);
      const run = Math.min(1, p.running / 2);
      const inf = infection(p);
      B.cells.push(p.x, p.y, Math.max(1, p.r), p.hue, Math.min(1, p.dcpu * 6), p.dwob, thr * 0.85, p.seed, bright(p), life, run, flags,
        ...(inf ? inf.col : [0, 0, 0]), inf ? inf.sev : 0);
    } else if (!p.dying || t < p.dying) {
      const [r, g, b] = hsv(p.hue, 0.45, 1);
      const a = 0.55 * bright(p) * Math.min(1, (t - p.born) * 2);
      B.mainPts.push(p.x, p.y, 3.2 + Math.min(3, p.dcpu * 60), r, g, b, a);
      const inf = infection(p);   // plankton too small for pili get a pulsing ring instead
      if (inf) B.rings.push(p.x, p.y, 7 + 3 * Math.sin(t * 3.2 + p.seed * 10), 1.6, ...inf.col, 0.85 * inf.sev * bright(p));
    }
    const par = world.procs.get(p.parent);
    if (p.cell && par && par.cell && isFinite(par.x) && !(p.dying && t > p.dying)) {
      const dx = p.x - par.x, dy = p.y - par.y, d = Math.hypot(dx, dy) + 1e-3;
      const grow = Math.min(1, (t - p.born) / 0.9);
      const [r, g, b] = hsv(par.hue, 0.5, 1);
      const a = (focus ? (focus.has(p.id) ? 0.6 : 0.05) : 0.16);
      B.ribs.push(par.x + dx / d * par.r, par.y + dy / d * par.r, p.x - dx / d * p.r, p.y - dy / d * p.r, 0.12 * (p.seed - 0.5), 1.6, grow, 0, r, g, b, a);
    }
  }
  const netPulse = 0.25 + Math.min(1.5, Math.log10(1 + (s.rx + s.tx) / 1024) / 3);
  for (const c of world.conns.values()) {
    if (t < c.born || c.grow <= 0) continue;
    const p = world.procs.get(c.id);
    if (!p || !isFinite(p.x) || t < p.born) continue;
    let ex, ey;
    if (c.peer) { const q = world.procs.get(c.peer); if (!q || !isFinite(q.x)) continue; ex = q.x; ey = q.y; }
    else { ex = c.spore.x; ey = c.spore.y; }
    const dx = ex - p.x, dy = ey - p.y, d = Math.hypot(dx, dy) + 1e-3;
    const r0 = p.cell ? p.r : 2;
    const [r, g, b] = portColor(c.port, !!c.peer);
    const lit = focus ? (focus.has(c.id) || (c.peer && focus.has(c.peer)) ? 1 : 0.12) : 1;
    B.ribs.push(p.x + dx / d * r0, p.y + dy / d * r0, ex, ey, c.curv, c.peer ? 2.0 : 1.2, Math.max(0, c.grow), netPulse * (c.peer ? 0.7 : 1), r, g, b, (c.peer ? 0.5 : 0.28) * lit);
  }
  for (const sp of world.spores.values()) {
    const [r, g, b] = portColor(sp.port || 443);
    const fl = Math.max(0, 1 - (t - sp.flash) / 1.5);
    const tw = 0.7 + 0.3 * Math.sin(t * 2 + sp.seed * 20);
    B.mainPts.push(sp.x, sp.y, 4 + 2.2 * Math.sqrt(Math.max(0, sp.count)) + fl * 10, r, g, b, (0.45 + fl * 0.6) * tw);
  }
  for (const q of parts) {
    const a = q.col[3] * Math.sin(Math.PI * Math.min(1, q.u * 1.15));
    B.trailPts.push(q.x, q.y, q.size, q.col[0], q.col[1], q.col[2], Math.max(0, a));
  }
  for (const rg of world.rings) {
    const u = (t - rg.t0) / rg.dur, e = 1 - Math.pow(1 - u, 3);
    B.rings.push(rg.x, rg.y, rg.r0 + (rg.r1 - rg.r0) * e, rg.w * (1 - u * 0.5), rg.col[0], rg.col[1], rg.col[2], rg.col[3] * (1 - u));
  }

  const hh = world.heart;
  hh.hover += ((world.hover && world.hover.kind === 'heart' ? 1 : 0) - hh.hover) * 0.2;
  R.frame({
    time: t, decay: 0.88, fever, commit: Math.min(1, ss.commit), io: ss.io, sedH: sedH(), dim: replay.on ? 0.75 : 1,
    heart: { x: hh.x, y: hh.y, R: hh.R, loads: world.cores, n: world.ncores || 1, beat: hh.beat, hover: hh.hover },
  });
  drawUI(t, focus);
}

// ------------------------------------------------------------------ 2D overlay: labels, HUD, legend
function drawUI(t, focus) {
  const dpr = window.devicePixelRatio || 1;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, W, H);
  ctx.textBaseline = 'middle';
  uiHits = [];
  const s = world.sys;
  const font = (px, w = 400) => `${w} ${px}px "Cascadia Mono", "JetBrains Mono", Consolas, ui-monospace, monospace`;

  if (!world.connected) {
    ctx.font = font(14); ctx.fillStyle = 'rgba(150,200,255,0.7)';
    ctx.fillText('waiting for the OSmosis daemon' + SYM.ell, 24, 28);
  }

  // app icons, riding in the nucleus (same wander as the shader's nucleus)
  for (const p of world.procs.values()) {
    if (!p.cell || !p.icon || p.dying || t < p.born || p.r < 16) continue;
    const sz = Math.min(40, p.r * 0.62);
    const nx = p.x + Math.sin(p.seed * 31 + t * 0.21) * 0.16 * p.r, ny = p.y + Math.cos(p.seed * 17 + t * 0.17) * 0.16 * p.r;
    ctx.globalAlpha = (focus ? (focus.has(p.id) ? 0.95 : 0.15) : 0.8) * Math.min(1, (t - p.born) / 1.5);
    ctx.drawImage(p.icon, nx - sz / 2, ny - sz / 2, sz, sz);
  }
  ctx.globalAlpha = 1;

  ctx.font = font(11);
  ctx.textAlign = 'center';
  for (const p of world.procs.values()) {
    if (!p.cell || p.dying || t < p.born || p.r < 26) continue;
    const a = focus ? (focus.has(p.id) ? 0.85 : 0.12) : 0.42;
    ctx.fillStyle = `rgba(225,240,255,${a})`;
    ctx.fillText(p.name.replace(/\.exe$/i, ''), p.x, p.y + p.r + 11);
  }
  for (const l of world.labels) {
    const p = world.procs.get(l.id);
    if (!p || !isFinite(p.x)) continue;
    const u = (t - l.t0) / l.dur;
    ctx.fillStyle = l.col ? rgba(l.col, 0.95 * Math.min(1, 3 * (1 - u))) : `rgba(200,255,220,${0.9 * (1 - u)})`;
    ctx.fillText(l.text, p.x, p.y - Math.max(p.r, 6) - 10 - u * 16);
  }
  ctx.font = font(10);
  for (const sp of world.spores.values()) {
    if (!(sp.labelUntil > t)) continue;
    const a = Math.min(1, (sp.labelUntil - t) / 0.8);
    ctx.fillStyle = `rgba(170,255,220,${0.85 * a})`;
    ctx.textAlign = sp.x < W * 0.2 ? 'left' : sp.x > W * 0.8 ? 'right' : 'center';
    const ox = sp.x < W * 0.2 ? 12 : sp.x > W * 0.8 ? -12 : 0, oy = sp.y < 60 ? 16 : 0;
    ctx.fillText((sp.host || sp.ip) + ':' + sp.port, sp.x + ox, sp.y + oy);
  }
  ctx.textAlign = 'left';

  const hv = world.hover;
  if (hv) {
    let lines = [];
    if (hv.kind === 'proc') {
      const p = hv.p;
      const chain = []; let cur = world.procs.get(p.parent), g = 0;
      while (cur && g++ < 4) { chain.unshift(cur.name); cur = world.procs.get(cur.parent); }
      const nconn = [...world.conns.values()].filter(c => c.id === p.id || c.peer === p.id).length;
      wantInfo(p);
      const inf = world.info.get(p.id);
      lines = [[p.name + '  ', 'pid ' + p.pid]];
      if (inf && inf.desc && inf.desc.toLowerCase() !== p.name.toLowerCase().replace(/\.exe$/, '')) lines.push(['', inf.desc]);
      if (inf) lines.push(['path', inf.path.length > 64 ? SYM.ell + inf.path.slice(-63) : inf.path]);
      for (const f of world.dx.get(p.id) || []) lines.push(['doctor', f.detail, DX[f.kind].col]);
      lines.push(
        ['cpu', (p.cpu * 100).toFixed(1) + '% of machine'],
        ['working set', fmtBytes(p.ws) + '   private ' + fmtBytes(p.priv)],
        ['threads', p.threads + (world.caps.thread_states ? '   running ' + p.running : '')],
      );
      if (world.caps.context_switches) lines.push(['ctx switches', fmtNum(p.cs) + '/s']);
      lines.push(['io', 'r ' + fmtRate(p.ior) + '   w ' + fmtRate(p.iow)]);
      if (world.caps.hard_faults) lines.push(['hard faults', p.hf.toFixed(0) + '/s']);
      lines.push(['tcp', nconn + ' established']);
      if (chain.length) lines.push(['lineage', chain.join(' ' + SYM.gt + ' ')]);
      if (world.host && p.pid === world.host.self_pid) lines.push(['', 'this is OSmosis observing itself']);
    } else if (hv.kind === 'spore') {
      const sp = hv.s;
      const owners = [...world.conns.values()].filter(c => c.spore === sp).map(c => world.procs.get(c.id)?.name).filter(Boolean);
      lines = [[sp.host || sp.ip, ''], ...(sp.host ? [['address', sp.ip]] : []), ['connections', String(sp.count)], ['from', [...new Set(owners)].slice(0, 4).join(', ')]];
    } else if (hv.kind === 'heart') {
      lines = [['heart', world.ncores + ' logical cores'], ['load', (s.cpu * 100).toFixed(0) + '%'], ['beat', fmtNum(s.cs) + ' context switches/s'], ['', 'click for the legend']];
    }
    ctx.font = font(11);
    const tw = Math.max(316, ...lines.map(([, v]) => 116 + ctx.measureText(v).width));
    const x = Math.max(4, Math.min(pointer.x + 16, W - tw - 14)), y = Math.min(pointer.y + 14, H - lines.length * 17 - 20);
    ctx.fillStyle = 'rgba(4,10,18,0.82)';
    ctx.strokeStyle = 'rgba(120,200,255,0.35)';
    ctx.beginPath(); ctx.roundRect(x, y, tw, lines.length * 17 + 12, 6); ctx.fill(); ctx.stroke();
    lines.forEach(([k, v, col], i) => {
      ctx.font = font(11, i === 0 ? 700 : 400);
      ctx.fillStyle = col ? rgba(col, 0.95) : i === 0 ? 'rgba(235,248,255,0.95)' : 'rgba(130,180,210,0.9)';
      ctx.fillText(k, x + 10, y + 14 + i * 17);
      ctx.fillStyle = col ? rgba(col, 0.95) : 'rgba(220,240,255,0.92)';
      ctx.fillText(v, x + (i === 0 ? 10 + ctx.measureText(k).width : 104), y + 14 + i * 17);
    });
  }

  if (world.showHud && world.host) {
    const D = '  ' + SYM.dot + '  ';
    const hud = [
      ['OSmosis', (world.host.hostname || '') + D + world.caps.provider],
      ['cpu', (s.cpu * 100).toFixed(0) + '%' + D + world.ncores + ' cores'],
      ['memory', fmtBytes(s.mem) + ' / ' + fmtBytes(s.memTotal) + D + 'commit ' + (100 * s.commit / s.commitLimit).toFixed(0) + '%'],
      ['scheduler', fmtNum(s.cs) + ' ctx/s' + D + fmtNum(s.hf) + ' hard faults/s'],
      ['disk', 'r ' + fmtRate(s.ioR) + '  w ' + fmtRate(s.ioW)],
      ['network', SYM.down + ' ' + fmtRate(s.rx) + '  ' + SYM.up + ' ' + fmtRate(s.tx)],
      ['culture', s.procs + ' processes' + D + s.conns + ' tcp'],
      ['observer', s.selfMs.toFixed(2) + ' ms/s sampling' + D + world.fps.toFixed(0) + ' fps'],
    ];
    hud.forEach(([k, v], i) => {
      ctx.fillStyle = i === 0 ? 'rgba(160,230,255,0.75)' : 'rgba(110,160,190,0.55)';
      ctx.font = font(11, i === 0 ? 700 : 400);
      ctx.fillText(k, 18, 22 + i * 16);
      ctx.fillStyle = 'rgba(200,225,240,0.6)';
      ctx.font = font(11);
      ctx.fillText(v, 98, 22 + i * 16);
    });
    ctx.fillStyle = 'rgba(110,160,190,0.4)';
    ctx.fillText('? legend   h hud   / search   drag / click cells   esc unpin', 18, 22 + hud.length * 16 + 6);
  }
  drawDoctor(font);
  drawTimeline(t, font);
  if (replay.on) {
    ctx.textAlign = 'center';
    ctx.font = font(14, 700); ctx.fillStyle = 'rgba(255,200,120,0.9)';
    ctx.fillText('REWIND  ' + fmtAgo(replay.end - replay.t) + '  ' + replay.speed + SYM.times, W / 2, 26);
    ctx.font = font(11); ctx.fillStyle = 'rgba(255,220,170,0.6)';
    ctx.fillText('click the timeline to seek  ' + SYM.dot + '  LIVE or Esc to return', W / 2, 46);
    ctx.textAlign = 'left';
  }
  if (world.searchOpen || world.search) {
    const q = world.search || '';
    const n = q ? [...world.procs.values()].filter(p => p.name.toLowerCase().includes(q.toLowerCase())).length : 0;
    const txt = '/ ' + q + (world.searchOpen && Math.floor(t * 2) % 2 ? '_' : ' ') + (q ? '   ' + n + ' match' + (n === 1 ? '' : 'es') : '   type a name, path or description');
    ctx.font = font(13); ctx.textAlign = 'center';
    const w = ctx.measureText(txt).width + 28;
    ctx.fillStyle = 'rgba(3,8,14,0.85)'; ctx.strokeStyle = 'rgba(120,200,255,0.45)';
    ctx.beginPath(); ctx.roundRect(W / 2 - w / 2, H - sedH() - 64, w, 28, 6); ctx.fill(); ctx.stroke();
    ctx.fillStyle = 'rgba(220,240,255,0.95)'; ctx.fillText(txt, W / 2, H - sedH() - 50);
    ctx.textAlign = 'left';
  }

  ctx.font = font(11);
  ctx.textAlign = 'right';
  const recent = world.ticker.filter(e => t - e.t < 12).slice(-7);
  recent.forEach((e, i) => {
    const a = Math.min(1, (12 - (t - e.t)) / 3) * 0.75;
    ctx.fillStyle = e.col ? rgba(e.col, Math.min(1, a * 1.25)) : e.k === 'spawn' ? `rgba(170,255,200,${a})` : e.k === 'exit' ? `rgba(255,170,170,${a})` : `rgba(160,220,255,${a})`;
    ctx.fillText(e.text, W - 18, H - sedH() - 18 - (recent.length - 1 - i) * 15);
  });
  ctx.textAlign = 'left';

  if (world.showHelp) {
    const L = [
      ['cell', 'a process; area = working set, colour = app lineage'],
      ['nucleus glow', 'CPU use'],
      ['membrane wobble', 'context switches'],
      ['granules', 'threads; lit ones are running right now'],
      ['plankton', 'small processes orbiting their parent'],
      ['tether', 'parent to child; budding = spawn, rupture = exit'],
      ['heart', 'one petal per core; beats with context switches'],
      ['gold particles', 'ATP: CPU time flowing to a process'],
      ['blue / amber', 'disk reads rising / writes sinking'],
      ['red vesicles', 'hard page faults'],
      ['filament + spore', 'TCP connection; spores cluster by organisation (green 443, yellow 80)'],
      ['cyan synapse', 'loopback TCP between two local processes'],
      ['amber rim / warm', 'commit pressure / CPU fever'],
      ['dashed ring', 'OSmosis itself'],
      ['spiky, pulsing cell', 'the doctor: violet leak, orange CPU hog, red thrashing,'],
      ['', 'lime spawn storm, blue connection burst (list top left)'],
      ['timeline', 'bottom left: CPU and memory, 10 min; click to rewind at 4' + SYM.times],
      ['/', 'search by name, path or description (preview window)'],
    ];
    const x = W / 2 - 290, y = H / 2 - L.length * 9 - 20;
    ctx.fillStyle = 'rgba(3,8,14,0.88)'; ctx.strokeStyle = 'rgba(120,200,255,0.35)';
    ctx.beginPath(); ctx.roundRect(x, y, 580, L.length * 18 + 24, 8); ctx.fill(); ctx.stroke();
    L.forEach(([k, v], i) => {
      ctx.font = font(11, 700); ctx.fillStyle = 'rgba(160,230,255,0.9)'; ctx.fillText(k, x + 16, y + 20 + i * 18);
      ctx.font = font(11); ctx.fillStyle = 'rgba(210,230,245,0.85)'; ctx.fillText(v, x + 150, y + 20 + i * 18);
    });
  }
}

// The doctor's findings, under the HUD. Hover an entry to light its lineage, click to pin it.
function drawDoctor(font) {
  const hud = world.showHud && world.host;
  if (!hud && !world.dxList.length) return;
  const vy = hud ? 22 + 9 * 16 + 16 : 22;
  ctx.textAlign = 'left';
  ctx.font = font(11, 700); ctx.fillStyle = 'rgba(160,230,255,0.75)';
  ctx.fillText('doctor', 18, vy);
  const n = world.dxList.length;
  ctx.font = font(11); ctx.fillStyle = n ? 'rgba(255,210,170,0.8)' : 'rgba(200,225,240,0.45)';
  ctx.fillText(n ? n + ' finding' + (n > 1 ? 's' : '') : 'no findings', 98, vy);
  world.dxList.slice(0, 6).forEach((f, i) => {
    const p = world.procs.get(f.id), y = vy + 19 + i * 17, c = DX[f.kind].col;
    const pulse = 0.65 + 0.35 * Math.sin(now() * 3.2 + i);
    ctx.fillStyle = rgba(c, 0.95 * pulse); ctx.beginPath(); ctx.arc(24, y, 4, 0, TAU); ctx.fill();
    const nm = p ? p.name : '?';
    ctx.font = font(11, 700); ctx.fillStyle = 'rgba(235,248,255,0.9)'; ctx.fillText(nm, 36, y);
    const nw = ctx.measureText(nm).width;
    ctx.font = font(11); ctx.fillStyle = rgba(c, 0.9); ctx.fillText(f.detail, 46 + nw, y);
    if (p) uiHits.push({ x: 14, y: y - 8, w: 46 + nw + ctx.measureText(f.detail).width, h: 16, proc: p, click: () => togglePin(p) });
  });
}

// Bottom left: CPU (area) and memory (line) for the last 10 minutes, diagnosis marks on top.
function drawTimeline(t, font) {
  const fr = hist.frames;
  const x0 = 18, w = Math.min(560, Math.max(260, W * 0.3)), h = 38, y0 = H - sedH() - h - 18;
  const tEnd = replay.on ? replay.end : fr.length ? fr[fr.length - 1][0] : 0;
  const X = (tm) => x0 + w * (1 - (tEnd - tm) / SPAN_MS);
  const hov = world.uiHover && world.uiHover.id === 'timeline';
  ctx.fillStyle = 'rgba(3,8,14,0.55)'; ctx.strokeStyle = hov || replay.on ? 'rgba(120,200,255,0.45)' : 'rgba(120,200,255,0.15)';
  ctx.beginPath(); ctx.roundRect(x0, y0, w, h, 5); ctx.fill(); ctx.stroke();
  ctx.save(); ctx.beginPath(); ctx.rect(x0, y0 - 8, w, h + 8); ctx.clip();
  if (fr.length > 1) {
    const yv = (v) => y0 + h - 3 - Math.min(1, v) * (h - 7);
    ctx.beginPath(); ctx.moveTo(X(fr[0][0]), y0 + h);
    for (const f of fr) ctx.lineTo(X(f[0]), yv(f[1]));
    ctx.lineTo(X(fr[fr.length - 1][0]), y0 + h); ctx.closePath();
    ctx.fillStyle = 'rgba(90,200,255,0.30)'; ctx.fill();
    ctx.beginPath();
    fr.forEach((f, i) => (i ? ctx.lineTo(X(f[0]), yv(f[2])) : ctx.moveTo(X(f[0]), yv(f[2]))));
    ctx.strokeStyle = 'rgba(200,140,255,0.65)'; ctx.lineWidth = 1; ctx.stroke();
    for (const f of fr) for (const [kind] of f[3]) { ctx.fillStyle = rgba(DX[kind].col, 0.95); ctx.fillRect(X(f[0]) - 1.5, y0 - 6, 3, 9); }
  }
  if (replay.on) { const px = X(replay.t); ctx.fillStyle = 'rgba(255,200,120,0.95)'; ctx.fillRect(px - 1, y0 - 6, 2, h + 6); }
  ctx.restore();
  ctx.font = font(10); ctx.fillStyle = 'rgba(150,190,215,0.5)';
  ctx.textAlign = 'left'; ctx.fillText(fr.length ? 'cpu' : 'recording' + SYM.ell, x0 + 6, y0 + 9);
  ctx.fillStyle = 'rgba(200,140,255,0.55)'; ctx.fillText('mem', x0 + 32, y0 + 9);
  ctx.fillStyle = 'rgba(150,190,215,0.45)'; ctx.fillText('-10 min', x0, y0 + h + 9);
  ctx.textAlign = 'right'; ctx.fillText(replay.on ? 'then' : 'now', x0 + w, y0 + h + 9);
  if (hov && fr.length) {
    const tm = tEnd - (1 - (pointer.x - x0) / w) * SPAN_MS;
    const near = fr.reduce((a, f) => (Math.abs(f[0] - tm) < Math.abs(a[0] - tm) ? f : a));
    const label = tm < fr[0][0] - 2000
      ? 'recording started ' + fmtAgo(tEnd - fr[0][0]).slice(1) + ' ago  ' + SYM.dot + '  click to rewind from there'
      : fmtAgo(tEnd - tm) + '  cpu ' + (near[1] * 100).toFixed(0) + '%  mem ' + (near[2] * 100).toFixed(0) + '%  ' + SYM.dot + '  click to rewind';
    ctx.fillStyle = 'rgba(220,240,255,0.7)'; ctx.fillRect(pointer.x - 0.5, y0, 1, h);
    ctx.textAlign = 'center'; ctx.font = font(11); ctx.fillStyle = 'rgba(220,240,255,0.9)';
    ctx.fillText(label, Math.max(x0 + 170, Math.min(pointer.x, x0 + w - 170)), y0 - 16);
  }
  ctx.textAlign = 'left';
  uiHits.push({ id: 'timeline', x: x0, y: y0 - 6, w, h: h + 6, click: (x) => {
    if (!fr.length) return;
    startReplay(Math.max(fr[0][0], tEnd - (1 - (x - x0) / w) * SPAN_MS));
  } });
  if (replay.on) {
    const bx = x0 + w + 10;
    ctx.fillStyle = 'rgba(255,200,120,0.15)'; ctx.strokeStyle = 'rgba(255,200,120,0.7)';
    ctx.beginPath(); ctx.roundRect(bx, y0 + 6, 56, h - 12, 5); ctx.fill(); ctx.stroke();
    ctx.font = font(11, 700); ctx.fillStyle = 'rgba(255,220,170,0.95)'; ctx.textAlign = 'center';
    ctx.fillText('LIVE', bx + 28, y0 + h / 2); ctx.textAlign = 'left';
    uiHits.push({ id: 'live', x: bx, y: y0 + 6, w: 56, h: h - 12, click: stopReplay });
  }
}

// ------------------------------------------------------------------ loop, with guardrails
function resize() {
  W = innerWidth; H = innerHeight;
  glCanvas.width = Math.round(W * DPR); glCanvas.height = Math.round(H * DPR);
  const ud = window.devicePixelRatio || 1;
  ui.width = Math.round(W * ud); ui.height = Math.round(H * ud);
  R.resize(W, H, glCanvas.width, glCanvas.height);
  const h = world.heart;
  h.x = W / 2; h.y = (H - sedH()) / 2 + 6; h.R = Math.min(W, H) * 0.085;
  for (const s of world.spores.values()) { const p = sporePos(s.ip, s.host); s.x = s.tx = p.x; s.y = s.ty = p.y; }
}
addEventListener('resize', resize);
resize();

function visible() { return document.visibilityState === 'visible' && world.hostVis === 'visible'; }
let lastVis = null;
function reportVisibility() {
  const v = visible();
  if (ws && ws.readyState === 1 && v !== lastVis) { ws.send(JSON.stringify({ type: 'vis', visible: v })); lastVis = v; }
}
document.addEventListener('visibilitychange', () => { reportVisibility(); kick(); });

let running = false, last = 0, fpsAcc = 0, fpsN = 0, fpsT = 0;
function kick() { if (!running && visible()) { running = true; last = performance.now(); requestAnimationFrame(loop); } }
function loop(ts) {
  if (!visible()) { running = false; return; }   // occluded, locked or hidden: zero frames
  requestAnimationFrame(loop);
  const t = now();
  const calm = world.sysS.cpu < 0.12 && t - world.lastEventAt > 5 && !world.hover && !world.drag;
  const fps = calm ? FPS_CALM : FPS_MAX;
  if (ts - last < 1000 / fps - 2) return;
  const dt = Math.min(0.1, (ts - last) / 1000);
  last = ts;
  fpsAcc += dt; fpsN++;
  if (t - fpsT > 1) { world.fps = fpsN / Math.max(1e-3, fpsAcc); fpsAcc = 0; fpsN = 0; fpsT = t; }
  if (t - hist.fetchedAt > 5 && world.connected) fetchHistory();
  replayStep(dt);
  step(dt);
  render(t);
}
window.__osmosis = world; // for debugging and the headless smoke test
connect();
kick();
if (window.ipc && window.ipc.postMessage) window.ipc.postMessage('ready'); // native host: re-send visibility now that hooks exist
