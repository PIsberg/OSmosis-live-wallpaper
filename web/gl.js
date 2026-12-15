// OSmosis renderer: WebGL2, no libraries.
//
// Passes per frame:
//   1. trails (half resolution, ping-pong): previous frame * decay, then filaments and particles
//      drawn additively. Upscaled with linear filtering, this is the glow and the motion trails.
//   2. screen: medium background -> trails composite -> crisp filaments -> heart -> rings ->
//      plankton and spores -> cells (premultiplied alpha, so cytoplasm occludes what is behind).
// Everything per-instance is uploaded once per frame with bufferSubData; no per-object draw calls.

const FS_TRI = `#version 300 es
out vec2 v_uv;
void main(){ vec2 p = vec2((gl_VertexID<<1)&2, gl_VertexID&2); v_uv = p; gl_Position = vec4(p*2.0-1.0, 0.0, 1.0); }`;

const NOISE = `
float hash(vec2 p){ p = fract(p*vec2(123.34, 456.21)); p += dot(p, p+45.32); return fract(p.x*p.y); }
float noise(vec2 p){ vec2 i=floor(p), f=fract(p); vec2 u=f*f*(3.0-2.0*f);
  return mix(mix(hash(i),hash(i+vec2(1,0)),u.x), mix(hash(i+vec2(0,1)),hash(i+vec2(1,1)),u.x), u.y); }`;

const BG_FS = `#version 300 es
precision highp float;
in vec2 v_uv; out vec4 o;
uniform vec2 u_res; uniform float u_time, u_fever, u_commit, u_io, u_sedH, u_dim;
uniform vec2 u_heart;
${NOISE}
void main(){
  vec2 px = vec2(v_uv.x, 1.0-v_uv.y)*u_res;                 // CSS px, origin top-left
  vec2 q = px/max(u_res.x,u_res.y);
  float n = noise(q*5.0 + vec2(u_time*0.015, -u_time*0.011))*0.6 + noise(q*13.0 - u_time*0.02)*0.4;
  vec3 c = mix(vec3(0.006,0.012,0.022), vec3(0.016,0.036,0.052), n);
  float hd = length(px-u_heart)/max(u_res.x,u_res.y);
  c += vec3(0.020,0.045,0.070)*exp(-hd*6.0);                 // light scattered around the heart
  vec2 cc = v_uv-0.5; cc.x *= u_res.x/u_res.y;
  c *= 1.0 - smoothstep(0.45, 1.05, length(cc))*0.8;        // microscope field vignette
  c = mix(c, c*vec3(2.4,0.95,0.6)+vec3(0.035,0.006,0.0), u_fever);
  float ed = min(min(px.x, u_res.x-px.x), min(px.y, u_res.y-px.y));
  c += vec3(0.55,0.32,0.05)*u_commit*exp(-ed*0.035)*(0.75+0.25*sin(u_time*2.0));
  // sediment bed (disk)
  float top = u_res.y - u_sedH*(0.82 + 0.18*noise(vec2(px.x*0.008, u_time*0.03)));
  float inSed = smoothstep(top-5.0, top+5.0, px.y);
  float grain = noise(px*0.21 + vec2(0.0, -u_time*(0.3+3.0*u_io)));
  vec3 sed = vec3(0.030,0.024,0.018) + vec3(0.09,0.07,0.045)*grain*(0.35+u_io);
  c = mix(c, sed, inSed*0.9);
  c += vec3(0.30,0.20,0.09)*exp(-abs(px.y-top)*0.22)*(0.12+0.7*u_io);
  o = vec4(c*u_dim, 1.0);
}`;

const FADE_FS = `#version 300 es
precision mediump float;
in vec2 v_uv; out vec4 o; uniform sampler2D u_tex; uniform float u_decay;
// the subtraction stops 8-bit residue from never reaching zero
void main(){ o = max(texture(u_tex, v_uv)*u_decay - 1.5/255.0, 0.0); }`;

const COPY_FS = `#version 300 es
precision mediump float;
in vec2 v_uv; out vec4 o; uniform sampler2D u_tex; uniform float u_gain;
void main(){ o = texture(u_tex, v_uv)*u_gain; }`;

// -------- cells: instanced quads, SDF membrane + nucleus + thread granules
const CELL_VS = `#version 300 es
layout(location=0) in vec4 a_a;   // x, y, r, hue
layout(location=1) in vec4 a_b;   // cpu, wobble, threads, seed
layout(location=2) in vec4 a_c;   // brightness, life(+birth / -death), running, flags
layout(location=3) in vec4 a_d;   // infection rgb, severity (0 = healthy)
uniform vec2 u_res;
out vec2 v_p; flat out vec4 v_b; flat out vec4 v_c; flat out vec4 v_d; flat out float v_hue; flat out float v_r;
const float PAD = 1.7;
void main(){
  vec2 corner = vec2(float(gl_VertexID & 1), float((gl_VertexID>>1) & 1))*2.0-1.0;
  v_p = corner*PAD;
  vec2 px = a_a.xy + corner*PAD*a_a.z;
  vec2 ndc = px/u_res*2.0-1.0; ndc.y = -ndc.y;
  gl_Position = vec4(ndc, 0.0, 1.0);
  v_b = a_b; v_c = a_c; v_d = a_d; v_hue = a_a.w; v_r = a_a.z;
}`;

const CELL_FS = `#version 300 es
precision highp float;
in vec2 v_p; flat in vec4 v_b; flat in vec4 v_c; flat in vec4 v_d; flat in float v_hue; flat in float v_r;
uniform float u_time;
out vec4 o;
vec3 hsv(float h, float s, float v){ vec3 k = clamp(abs(mod(h*6.0+vec3(0,4,2),6.0)-3.0)-1.0, 0.0, 1.0); return v*mix(vec3(1), k, s); }
float h21(vec2 p){ p = fract(p*vec2(233.34, 851.73)); p += dot(p, p+23.45); return fract(p.x*p.y); }
void main(){
  float cpu=v_b.x, wob=v_b.y, thr=v_b.z, seed=v_b.w;
  float bright=v_c.x, life=v_c.y, run=v_c.z, flags=v_c.w;
  float t = u_time;
  float d = length(v_p), a = atan(v_p.y, v_p.x);
  float death = clamp(-life, 0.0, 1.0), birth = clamp(life, 0.0, 1.0);
  float w = 0.03 + 0.10*wob;
  float R = 1.0 + w*sin(a*5.0 + t*(1.1+wob*3.0) + seed*40.0)
                + w*0.6*sin(a*3.0 - t*0.8 + seed*17.0)
                + 0.015*sin(a*11.0 + t*2.3 + seed*9.0);
  // infection (the doctor's diagnosis): pili sprout from the membrane
  float sev = v_d.a;
  float pulse = 0.55 + 0.45*sin(t*3.2 + seed*10.0);
  R += sev*0.17*pow(abs(sin(a*9.0 + seed*13.0 + t*0.5)), 12.0);
  R *= 1.0 + death*0.45;
  float e = d - R;
  float px = 1.2/max(v_r, 1.0);
  vec3 col = hsv(v_hue, 0.58, 1.0);
  // rupture: membrane segments vanish one by one while dying
  float seg = floor((a+3.14159)/6.28318*14.0);
  float keep = step(death*1.15, h21(vec2(seg, seed*91.0)));
  float mem = smoothstep(px*1.8+0.025, 0.0, abs(e)) * mix(1.0, keep, step(0.001, death));
  float inside = smoothstep(px, -px, e) * (1.0-death);
  float halo = exp(-max(e, 0.0)*5.0)*0.22*(1.0-inside);
  vec2 q = v_p*3.0 + seed*10.0;
  float cyto = 0.07 + 0.05*sin(q.x*1.7 + t*0.5)*sin(q.y*1.9 - t*0.4);
  vec2 nc = vec2(sin(seed*31.0 + t*0.21), cos(seed*17.0 + t*0.17))*0.16;
  float nd = length(v_p - nc);
  float nr = 0.28 + 0.04*sin(t*1.5 + seed*5.0);
  float nuc = smoothstep(nr+px, nr-px, nd);
  float nglow = exp(-nd*nd*16.0)*(0.10 + 2.2*cpu);
  float ang = t*0.12*(0.5+seed);
  mat2 rot = mat2(cos(ang), -sin(ang), sin(ang), cos(ang));
  vec2 g = rot*v_p*4.5;
  vec2 gi = floor(g), gf = fract(g)-0.5;
  float hh = h21(gi + seed*7.0);
  vec2 off = (vec2(h21(gi+1.3), h21(gi+2.7))-0.5)*0.5;
  float blink = 0.5 + 0.5*sin(t*(2.0+hh*7.0) + hh*30.0);
  float gran = step(1.0-thr, hh)*smoothstep(0.14, 0.05, length(gf-off))*(0.25+0.9*blink*run)*step(d, R*0.86)*inside;
  vec3 c = vec3(0.0); float alpha = 0.0;
  c += col*cyto*inside;                                alpha += inside*0.62;
  c += mix(col, vec3(1.0), 0.3)*mem*(0.85 + 1.8*birth); alpha = max(alpha, mem*0.8);
  c += col*halo;
  c += mix(col, vec3(1.0, 0.93, 0.78), 0.65)*nglow*inside + col*nuc*0.30*inside;
  c += mix(col, vec3(1.0), 0.55)*gran*0.85;
  // infection: tinted membrane and cytoplasm, and a pulsing halo in the condition's colour
  c += v_d.rgb*(mem*0.9 + inside*0.10*pulse)*sev;
  c += v_d.rgb*sev*exp(-max(e, 0.0)*5.0)*(1.0-inside)*pulse*0.9;
  float obs = mod(flags, 2.0), pinned = floor(flags/2.0 + 0.01);
  // observer: this daemon, marked with a dashed outer ring
  c += vec3(0.75, 0.95, 1.0)*obs*step(0.5, fract(a*2.546 + t*0.4))*smoothstep(0.05, 0.0, abs(d-1.32))*0.9;
  // pinned (dyed) lineage: bright outline
  c += vec3(1.0)*pinned*smoothstep(0.06, 0.0, abs(d-1.18))*0.8;
  o = vec4(c*bright, alpha*bright);
}`;

// -------- ribbons: tethers and filaments as instanced quadratic Bezier strips
const RIB_VS = `#version 300 es
layout(location=0) in vec4 a_p;   // p0, p1
layout(location=1) in vec4 a_q;   // curvature, width, grow(0..1), pulse speed
layout(location=2) in vec4 a_col;
uniform vec2 u_res; uniform float u_time; uniform float u_wscale;
out float v_u; out float v_side; flat out vec4 v_col; flat out float v_speed; flat out float v_seed;
const float N = 20.0;
void main(){
  int seg = gl_VertexID >> 1;
  float side = float(gl_VertexID & 1)*2.0-1.0;
  float u = float(seg)/N*a_q.z;
  vec2 p0 = a_p.xy, p1 = a_p.zw, d = p1-p0;
  float L = length(d) + 1e-3;
  vec2 n = vec2(-d.y, d.x)/L;
  float seed = fract(sin(dot(p0+p1, vec2(12.9898, 78.233)))*43758.5453);
  vec2 c = (p0+p1)*0.5 + n*L*(a_q.x + 0.04*sin(u_time*0.7 + seed*20.0));
  float iu = 1.0-u;
  vec2 p = iu*iu*p0 + 2.0*iu*u*c + u*u*p1;
  vec2 tg = 2.0*iu*(c-p0) + 2.0*u*(p1-c);
  vec2 nn = normalize(vec2(-tg.y, tg.x) + 1e-6);
  p += nn*side*a_q.y*u_wscale*0.5;
  v_u = u; v_side = side; v_col = a_col; v_speed = a_q.w; v_seed = seed;
  vec2 ndc = p/u_res*2.0-1.0; ndc.y = -ndc.y;
  gl_Position = vec4(ndc, 0.0, 1.0);
}`;

const RIB_FS = `#version 300 es
precision highp float;
in float v_u; in float v_side; flat in vec4 v_col; flat in float v_speed; flat in float v_seed;
uniform float u_time; uniform float u_gain;
out vec4 o;
void main(){
  float soft = smoothstep(0.0, 0.9, 1.0-abs(v_side));
  float pulse = v_speed > 0.0 ? pow(fract(v_u*1.5 - u_time*v_speed + v_seed), 10.0)*2.5 : 0.0;
  float a = v_col.a*soft*(0.5 + pulse)*u_gain;
  o = vec4(v_col.rgb*a, a);
}`;

// -------- points: particles, plankton, spores (soft discs)
const PT_VS = `#version 300 es
layout(location=0) in vec3 a_p;    // x, y, size(css px)
layout(location=1) in vec4 a_col;
uniform vec2 u_res; uniform float u_pscale;
flat out vec4 v_col;
void main(){
  vec2 ndc = a_p.xy/u_res*2.0-1.0; ndc.y = -ndc.y;
  gl_Position = vec4(ndc, 0.0, 1.0);
  gl_PointSize = max(a_p.z*u_pscale, 1.0);
  v_col = a_col;
}`;

const PT_FS = `#version 300 es
precision mediump float;
flat in vec4 v_col; out vec4 o;
void main(){
  vec2 c = gl_PointCoord*2.0-1.0;
  float d = dot(c, c);
  float a = (exp(-d*5.0) + smoothstep(0.25, 0.0, d)*0.6)*v_col.a*step(d, 1.0);
  o = vec4(v_col.rgb*a, a);
}`;

// -------- rings: shock waves, ripples, ignitions
const RING_VS = `#version 300 es
layout(location=0) in vec4 a_r;    // x, y, radius, width
layout(location=1) in vec4 a_col;
uniform vec2 u_res;
out vec2 v_p; flat out vec4 v_r; flat out vec4 v_col;
void main(){
  vec2 corner = vec2(float(gl_VertexID & 1), float((gl_VertexID>>1) & 1))*2.0-1.0;
  float ext = a_r.z + a_r.w*2.0;
  vec2 px = a_r.xy + corner*ext;
  v_p = corner*ext; v_r = a_r; v_col = a_col;
  vec2 ndc = px/u_res*2.0-1.0; ndc.y = -ndc.y;
  gl_Position = vec4(ndc, 0.0, 1.0);
}`;

const RING_FS = `#version 300 es
precision mediump float;
in vec2 v_p; flat in vec4 v_r; flat in vec4 v_col; out vec4 o;
void main(){
  float d = abs(length(v_p) - v_r.z);
  float a = exp(-d*d/(v_r.w*v_r.w))*v_col.a;
  o = vec4(v_col.rgb*a, a);
}`;

// -------- the heart: one petal per logical core
const HEART_VS = `#version 300 es
uniform vec2 u_res; uniform vec2 u_c; uniform float u_R;
out vec2 v_p;
void main(){
  vec2 corner = vec2(float(gl_VertexID & 1), float((gl_VertexID>>1) & 1))*2.0-1.0;
  v_p = corner*1.6;
  vec2 px = u_c + v_p*u_R;
  vec2 ndc = px/u_res*2.0-1.0; ndc.y = -ndc.y;
  gl_Position = vec4(ndc, 0.0, 1.0);
}`;

const HEART_FS = `#version 300 es
precision highp float;
in vec2 v_p; out vec4 o;
uniform float u_loads[64]; uniform int u_n; uniform float u_beat, u_time, u_fever, u_dim, u_hover;
void main(){
  float d = length(v_p);
  float a = mod(atan(v_p.x, -v_p.y) + 6.28318, 6.28318);   // 0 at the top, clockwise
  float n = float(max(u_n, 1));
  float fi = a/6.28318*n;
  int i = min(int(floor(fi)), 63);
  float f = fract(fi);
  float load = u_loads[i];
  float core = 0.30 + 0.035*u_beat;
  float shape = pow(sin(f*3.14159), 0.8);
  float petal = core + (0.10 + 0.95*load)*0.68*shape;
  float inPetal = smoothstep(petal+0.015, petal-0.015, d)*step(core*0.92, d);
  float rim = exp(-abs(d-petal)*45.0)*shape*step(core, d);
  float vein = exp(-abs(f-0.5)*n*2.2)*inPetal;
  vec3 cool = vec3(0.15, 0.72, 1.0), hot = vec3(1.0, 0.30, 0.52);
  vec3 pc = mix(cool, hot, smoothstep(0.35, 0.9, load));
  pc = mix(pc, vec3(1.0, 0.96, 0.9), smoothstep(0.93, 1.0, load));
  vec3 c = pc*inPetal*(0.10 + 0.40*load)*(0.55 + 0.45*shape) + pc*rim*(0.45 + 0.8*load) + pc*vein*0.25*(0.3+load);
  float cm = smoothstep(core+0.01, core-0.01, d);
  vec3 cc = mix(vec3(0.55, 0.88, 1.0), vec3(1.0, 0.45, 0.35), u_fever);
  c += cc*cm*(0.20 + 0.95*u_beat)*(1.0 - 0.55*d/core);
  c += cc*exp(-d*d*5.0)*0.22*(0.35 + u_beat);
  c += vec3(0.8, 0.95, 1.0)*u_hover*exp(-abs(d-1.3)*30.0)*0.6;
  float al = clamp(max(c.r, max(c.g, c.b)), 0.0, 1.0);
  o = vec4(c*u_dim, al*u_dim);
}`;

function compile(gl, type, src) {
  const s = gl.createShader(type);
  gl.shaderSource(s, src);
  gl.compileShader(s);
  if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error('shader: ' + gl.getShaderInfoLog(s) + '\n' + src.split('\n').slice(0, 3).join('\n'));
  return s;
}

function program(gl, vs, fs) {
  const p = gl.createProgram();
  gl.attachShader(p, compile(gl, gl.VERTEX_SHADER, vs));
  gl.attachShader(p, compile(gl, gl.FRAGMENT_SHADER, fs));
  gl.linkProgram(p);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error('link: ' + gl.getProgramInfoLog(p));
  const u = {};
  const n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS);
  for (let i = 0; i < n; i++) {
    const info = gl.getActiveUniform(p, i);
    u[info.name.replace('[0]', '')] = gl.getUniformLocation(p, info.name);
  }
  return { p, u };
}

// An instanced batch: one dynamic buffer, attributes described as [location, size] in floats.
function batch(gl, layout, maxInstances, instanced = true) {
  const stride = layout.reduce((s, [, n]) => s + n, 0);
  const data = new Float32Array(maxInstances * stride);
  const vao = gl.createVertexArray();
  const buf = gl.createBuffer();
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, data.byteLength, gl.DYNAMIC_DRAW);
  let off = 0;
  for (const [loc, n] of layout) {
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, n, gl.FLOAT, false, stride * 4, off * 4);
    gl.vertexAttribDivisor(loc, instanced ? 1 : 0);   // per-instance data for quads and strips, per-vertex for points
    off += n;
  }
  gl.bindVertexArray(null);
  return { vao, buf, data, stride, max: maxInstances, n: 0,
    reset() { this.n = 0; },
    push(...v) { if (this.n >= this.max) return; this.data.set(v, this.n * this.stride); this.n++; },
    upload() { gl.bindBuffer(gl.ARRAY_BUFFER, this.buf); gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.data, 0, this.n * this.stride); } };
}

export function createRenderer(canvas) {
  const gl = canvas.getContext('webgl2', { antialias: false, alpha: false, depth: false, stencil: false, powerPreference: 'low-power', preserveDrawingBuffer: false });
  if (!gl) throw new Error('WebGL2 is not available');
  const P = {
    bg: program(gl, FS_TRI, BG_FS), fade: program(gl, FS_TRI, FADE_FS), copy: program(gl, FS_TRI, COPY_FS),
    cell: program(gl, CELL_VS, CELL_FS), rib: program(gl, RIB_VS, RIB_FS), pt: program(gl, PT_VS, PT_FS),
    ring: program(gl, RING_VS, RING_FS), heart: program(gl, HEART_VS, HEART_FS),
  };
  const empty = gl.createVertexArray();
  const B = {
    cells: batch(gl, [[0, 4], [1, 4], [2, 4], [3, 4]], 512),
    ribs: batch(gl, [[0, 4], [1, 4], [2, 4]], 4096),
    trailPts: batch(gl, [[0, 3], [1, 4]], 6000, false),
    mainPts: batch(gl, [[0, 3], [1, 4]], 2048, false),
    rings: batch(gl, [[0, 4], [1, 4]], 256),
  };

  let W = 1, H = 1, BW = 1, BH = 1;
  let trail = [];
  function makeTarget(w, h) {
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const fb = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    return { tex, fb, w, h };
  }

  function resize(cssW, cssH, backW, backH) {
    W = cssW; H = cssH; BW = backW; BH = backH;
    for (const t of trail) { gl.deleteTexture(t.tex); gl.deleteFramebuffer(t.fb); }
    const tw = Math.max(1, BW >> 1), th = Math.max(1, BH >> 1);
    trail = [makeTarget(tw, th), makeTarget(tw, th)];
  }

  function use(prog, extra) {
    gl.useProgram(prog.p);
    if (prog.u.u_res) gl.uniform2f(prog.u.u_res, W, H);
    for (const [k, v] of Object.entries(extra || {})) {
      const loc = prog.u[k];
      if (loc == null) continue;
      if (typeof v === 'number') gl.uniform1f(loc, v);
      else if (v.int) gl.uniform1i(loc, v.int);
      else if (v.length === 2) gl.uniform2f(loc, v[0], v[1]);
      else gl.uniform1fv(loc, v);
    }
  }

  function drawInstanced(b, mode, verts) {
    if (!b.n) return;
    b.upload();
    gl.bindVertexArray(b.vao);
    gl.drawArraysInstanced(mode, 0, verts, b.n);
  }

  function drawPoints(b) {
    if (!b.n) return;
    b.upload();
    gl.bindVertexArray(b.vao);
    gl.drawArrays(gl.POINTS, 0, b.n);
  }

  // f: frame description from the world (see main.js render()).
  function frame(f) {
    const t = f.time;
    const additive = () => { gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE); };
    const premult = () => { gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA); };

    // 1. trails
    const [src, dst] = trail;
    gl.bindFramebuffer(gl.FRAMEBUFFER, dst.fb);
    gl.viewport(0, 0, dst.w, dst.h);
    gl.disable(gl.BLEND);
    use(P.fade, { u_decay: f.decay });
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, src.tex);
    gl.uniform1i(P.fade.u.u_tex, 0);
    gl.bindVertexArray(empty);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    additive();
    use(P.rib, { u_time: t, u_wscale: 2.0, u_gain: 0.4 });   // glow only: full strength ghosts into bundles
    drawInstanced(B.ribs, gl.TRIANGLE_STRIP, 42);
    use(P.pt, { u_pscale: 0.5 * BW / W });
    drawPoints(B.trailPts);
    trail = [dst, src];

    // 2. screen
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, BW, BH);
    gl.disable(gl.BLEND);
    use(P.bg, { u_time: t, u_fever: f.fever, u_commit: f.commit, u_io: f.io, u_sedH: f.sedH, u_dim: f.dim, u_heart: [f.heart.x, f.heart.y] });
    gl.bindVertexArray(empty);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    additive();
    use(P.copy, { u_gain: 1.0 });
    gl.bindTexture(gl.TEXTURE_2D, dst.tex);
    gl.uniform1i(P.copy.u.u_tex, 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    use(P.rib, { u_time: t, u_wscale: 1.0, u_gain: 1.0 });
    drawInstanced(B.ribs, gl.TRIANGLE_STRIP, 42);
    use(P.heart, { u_c: [f.heart.x, f.heart.y], u_R: f.heart.R, u_loads: f.heart.loads, u_n: { int: f.heart.n }, u_beat: f.heart.beat, u_time: t, u_fever: f.fever, u_dim: f.dim, u_hover: f.heart.hover });
    gl.bindVertexArray(empty);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    use(P.ring, {});
    drawInstanced(B.rings, gl.TRIANGLE_STRIP, 4);
    use(P.pt, { u_pscale: BW / W });
    drawPoints(B.mainPts);
    premult();
    use(P.cell, { u_time: t });
    drawInstanced(B.cells, gl.TRIANGLE_STRIP, 4);
    gl.bindVertexArray(null);
  }

  return { gl, B, resize, frame };
}
