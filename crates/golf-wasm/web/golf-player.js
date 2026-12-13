// Draws a GOLF document over a <video>, live, with the reference renderer
// compiled to WebAssembly.
//
//   import { GolfRenderer, GolfPlayer } from "./golf-player.js";
//   const renderer = await GolfRenderer.load("golf_wasm.wasm");
//   const player = new GolfPlayer(renderer, video, canvas);
//   await player.open("overlay.gol", { lang: "fr" });
//   await player.setLanguage("ja");
//
// The page lays the canvas over the video, the same size, and makes it
// ignore the pointer. The player sizes the canvas's pixels to the screen,
// so the graphics are as sharp as the display, whatever the video's
// resolution. Fonts and images are fetched relative to the document.
//
// Links: the player puts an invisible <a> over each link on screen, in a
// layer it adds after the canvas, so the browser provides the pointer, the
// keyboard focus and its ring, and the accessibility tree. The canvas's
// parent must be positioned (`position: relative`, say) for the layer to
// sit over the canvas. A link to a time seeks the video; a web address
// opens in a new tab. The link under the pointer or with the focus is drawn
// with its `hoverStyle`. Options:
//
//   new GolfPlayer(renderer, video, canvas, {
//     links: false,                      // no links at all
//     onLink: ({ label, address, time }) => confirm(`Open ${address}?`),
//   });
//
// `onLink` is called before a link is followed, with `address` or `time`
// (seconds); returning false stops it.
//
// Live updates: the page delivers them, however they reach it (a WebSocket,
// server-sent events, timed metadata in the stream), and the player draws
// frames from each one's time on with it:
//
//   player.update({ strings: { "home-score": "1" } });
//   player.update({
//     strings: { "lt-name": "Ana Cruz", "lt-note": { en: "Goal", fil: "Gol" } },
//     set: [{ ref: "lower", attr: "begin", value: "now" }],
//   });
//   player.update(text);   // an <update> or <updates>, as XML or JSON text
//
// An update with no `at` holds from the frame on screen. `at` is a time in
// the document's own time, as the document writes times ("00:12:03:10",
// "723.4s"); `reset: true` puts back everything earlier updates set. An
// update that cannot be applied throws and changes nothing. Updates are
// kept through a resize or a change of language, and forgotten by `open`.
//
// The graphics chip composites the frames where it can, through WebGL 2, or
// WebGL 1 with its `EXT_sRGB` extension: the processor then only shapes the
// text and the outlines, and what the chip cannot draw. `player.gpu` is
// what the chip says it is, or null when the processor is drawing the whole
// picture, which it does wherever there is no such WebGL, for an HDR
// document, on a canvas the page has already taken a "2d" context from, and
// with `webgl: false`:
//
//   new GolfPlayer(renderer, video, canvas, { webgl: false });
//
// The picture is the same either way, to within a code value or two.
//
// Not done yet: blend modes other than `normal` need the video's pixels,
// and are drawn as `normal`.

const TICKS = 90000; // per second: every common frame rate divides it

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// What the module imports as `golf_gl`: the WebGL calls its compositor
// makes. The module knows a context, and each of a context's objects, by a
// number; `contexts` has what each context's number stands for.
function glImports(module, contexts) {
  const bytes = (ptr, len) => new Uint8Array(module.memory.buffer, ptr, len);
  const text = (ptr, len) => decoder.decode(bytes(ptr, len));
  // Writes as much of some text as there is room for; returns its length.
  const say = (words, ptr, cap) => {
    const data = encoder.encode(words ?? "");
    bytes(ptr, cap).set(data.subarray(0, cap));
    return data.length;
  };
  const gl = (ctx) => contexts.get(ctx).gl;
  const thing = (ctx, id) => contexts.get(ctx).things.get(id) ?? null;
  const keep = (ctx, object) => {
    if (!object) return 0;
    const context = contexts.get(ctx);
    context.things.set(context.next, object);
    return context.next++;
  };
  const kinds = ["Buffer", "Texture", "Framebuffer", "Program", "Shader"];
  return {
    gl_version: (ctx) => (contexts.get(ctx).version),
    gl_extensions: (ctx, ptr, cap) => say((gl(ctx).getSupportedExtensions() ?? []).join(" "), ptr, cap),
    gl_get_i32: (ctx, name) => gl(ctx).getParameter(name) ?? 0,
    gl_get_string: (ctx, name, ptr, cap) => say(String(gl(ctx).getParameter(name) ?? ""), ptr, cap),

    gl_create: (ctx, kind, arg) => keep(ctx, gl(ctx)[`create${kinds[kind]}`](arg)),
    gl_delete: (ctx, kind, id) => {
      gl(ctx)[`delete${kinds[kind]}`](thing(ctx, id));
      contexts.get(ctx).things.delete(id);
    },

    gl_bind_buffer: (ctx, target, id) => gl(ctx).bindBuffer(target, thing(ctx, id)),
    gl_buffer_data: (ctx, target, ptr, len, usage) => gl(ctx).bufferData(target, bytes(ptr, len), usage),
    gl_bind_texture: (ctx, target, id) => gl(ctx).bindTexture(target, thing(ctx, id)),
    gl_active_texture: (ctx, unit) => gl(ctx).activeTexture(unit),
    gl_tex_image_2d: (ctx, target, level, internal, width, height, format, type, ptr, len) =>
      gl(ctx).texImage2D(target, level, internal, width, height, 0, format, type, ptr ? bytes(ptr, len) : null),
    gl_tex_parameter_i32: (ctx, target, name, value) => gl(ctx).texParameteri(target, name, value),
    gl_bind_framebuffer: (ctx, target, id) => gl(ctx).bindFramebuffer(target, thing(ctx, id)),
    gl_framebuffer_texture_2d: (ctx, target, attachment, textureTarget, id, level) =>
      gl(ctx).framebufferTexture2D(target, attachment, textureTarget, thing(ctx, id), level),
    gl_check_framebuffer_status: (ctx, target) => gl(ctx).checkFramebufferStatus(target),

    gl_clear_color: (ctx, r, g, b, a) => gl(ctx).clearColor(r, g, b, a),
    gl_clear: (ctx, mask) => gl(ctx).clear(mask),
    gl_viewport: (ctx, x, y, width, height) => gl(ctx).viewport(x, y, width, height),
    gl_enable: (ctx, what) => gl(ctx).enable(what),
    gl_disable: (ctx, what) => gl(ctx).disable(what),
    gl_blend_func: (ctx, src, dst) => gl(ctx).blendFunc(src, dst),
    gl_draw_arrays: (ctx, mode, first, count) => gl(ctx).drawArrays(mode, first, count),
    gl_finish: (ctx) => gl(ctx).finish(),
    gl_pixel_store_i32: (ctx, name, value) => gl(ctx).pixelStorei(name, value),
    gl_read_pixels: (ctx, x, y, width, height, format, type, ptr, len) =>
      gl(ctx).readPixels(x, y, width, height, format, type, bytes(ptr, len)),

    gl_shader_source: (ctx, id, ptr, len) => gl(ctx).shaderSource(thing(ctx, id), text(ptr, len)),
    gl_compile_shader: (ctx, id) => gl(ctx).compileShader(thing(ctx, id)),
    gl_shader_compiled: (ctx, id) => (gl(ctx).getShaderParameter(thing(ctx, id), 0x8b81) ? 1 : 0),
    gl_shader_log: (ctx, id, ptr, cap) => say(gl(ctx).getShaderInfoLog(thing(ctx, id)), ptr, cap),
    gl_attach_shader: (ctx, program, shader) => gl(ctx).attachShader(thing(ctx, program), thing(ctx, shader)),
    gl_bind_attrib_location: (ctx, id, index, ptr, len) =>
      gl(ctx).bindAttribLocation(thing(ctx, id), index, text(ptr, len)),
    gl_link_program: (ctx, id) => gl(ctx).linkProgram(thing(ctx, id)),
    gl_program_linked: (ctx, id) => (gl(ctx).getProgramParameter(thing(ctx, id), 0x8b82) ? 1 : 0),
    gl_program_log: (ctx, id, ptr, cap) => say(gl(ctx).getProgramInfoLog(thing(ctx, id)), ptr, cap),
    gl_uniform_location: (ctx, id, ptr, len) =>
      keep(ctx, gl(ctx).getUniformLocation(thing(ctx, id), text(ptr, len))),
    gl_use_program: (ctx, id) => gl(ctx).useProgram(thing(ctx, id)),

    gl_uniform_1f: (ctx, at, x) => gl(ctx).uniform1f(thing(ctx, at), x),
    gl_uniform_1fv: (ctx, at, ptr, count) =>
      gl(ctx).uniform1fv(thing(ctx, at), new Float32Array(module.memory.buffer, ptr, count)),
    gl_uniform_1i: (ctx, at, x) => gl(ctx).uniform1i(thing(ctx, at), x),
    gl_uniform_2f: (ctx, at, x, y) => gl(ctx).uniform2f(thing(ctx, at), x, y),
    gl_uniform_4f: (ctx, at, x, y, z, w) => gl(ctx).uniform4f(thing(ctx, at), x, y, z, w),
    gl_enable_vertex_attrib_array: (ctx, index) => gl(ctx).enableVertexAttribArray(index),
    gl_vertex_attrib_pointer: (ctx, index, size, type, normalized, stride, offset) =>
      gl(ctx).vertexAttribPointer(index, size, type, !!normalized, stride, offset),
  };
}

/** The WebAssembly module. One can serve any number of players. */
export class GolfRenderer {
  #exports;
  #contexts;
  #nextContext = 1;

  constructor(instance, contexts = new Map()) {
    this.#exports = instance.exports;
    this.#contexts = contexts;
  }

  static async load(url) {
    const response = fetch(url);
    // The imports need the module's memory, which is there once it is made.
    const module = { memory: null };
    const contexts = new Map();
    const imports = { golf_gl: glImports(module, contexts) };
    let result;
    try {
      result = await WebAssembly.instantiateStreaming(response, imports);
    } catch {
      // Servers that do not send application/wasm.
      result = await WebAssembly.instantiate(await (await fetch(url)).arrayBuffer(), imports);
    }
    module.memory = result.instance.exports.memory;
    return new GolfRenderer(result.instance, contexts);
  }

  /** Gives a WebGL context a number for the module to call it by. */
  addContext(gl) {
    const version = typeof WebGL2RenderingContext !== "undefined" && gl instanceof WebGL2RenderingContext ? 2 : 1;
    // WebGL 1 has an extension only once it has been asked for.
    if (version === 1) gl.getExtension("EXT_sRGB");
    this.#contexts.set(this.#nextContext, { gl, version, things: new Map(), next: 1 });
    return this.#nextContext++;
  }

  /** Forgets a context, once the module has stopped using it. */
  removeContext(id) {
    this.#contexts.delete(id);
  }

  get exports() {
    return this.#exports;
  }

  /** A view of the module's memory. Make a new one after every call in: memory can move. */
  bytes(ptr, len) {
    return new Uint8Array(this.#exports.memory.buffer, ptr, len);
  }

  /** Calls `use(ptr, len)` with the bytes copied into the module. */
  with(bytes, use) {
    const ptr = this.#exports.golf_alloc(bytes.length);
    this.bytes(ptr, bytes.length).set(bytes);
    try {
      return use(ptr, bytes.length);
    } finally {
      this.#exports.golf_free(ptr, bytes.length);
    }
  }
}

// The time of the frame the video is showing. A frame callback gives the
// exact time of the presented frame, which is better than currentTime, but
// Firefox keeps counting through a loop (12.03 s for the first frame of the
// second pass of a 12 s clip), so times that are far from the video's
// position are wrapped, and distrusted if still far.
function frameTime(video, frame) {
  const position = video.currentTime;
  if (!frame) return position;
  let time = frame.mediaTime;
  const far = () => Math.abs(time - position) > 0.25;
  if (far() && Number.isFinite(video.duration) && video.duration > 0) time %= video.duration;
  return far() ? position : time;
}

// Whether a point is inside the four corners of a link's area.
function inside(corners, x, y) {
  let positive = 0;
  let negative = 0;
  for (let i = 0; i < 4; i++) {
    const [ax, ay] = corners[i];
    const [bx, by] = corners[(i + 1) % 4];
    const side = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
    if (side > 0) positive++;
    else if (side < 0) negative++;
  }
  return positive === 0 || negative === 0;
}

// What makes a link the same link from one frame to the next.
const identity = (link) => `${link.address ?? `#t=${link.time}`}\n${link.label ?? ""}`;

function clock(seconds) {
  const whole = Math.max(0, Math.floor(seconds));
  const pad = (n) => String(n).padStart(2, "0");
  const [h, m, sec] = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
  return h ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`;
}

// Puts a frame the processor drew on a canvas that has a WebGL context, for
// what the chip cannot composite: the frame is a texture, drawn over the
// whole canvas with colour multiplied by alpha, as the canvas takes it.
class Blitter {
  #gl;
  #program;
  #buffer;
  #texture;
  #size = [0, 0];

  constructor(gl) {
    this.#gl = gl;
    const shader = (type, source) => {
      const made = gl.createShader(type);
      gl.shaderSource(made, source);
      gl.compileShader(made);
      return made;
    };
    this.#program = gl.createProgram();
    gl.attachShader(this.#program, shader(gl.VERTEX_SHADER, `
      attribute vec2 pos;
      varying vec2 uv;
      void main() {
        uv = vec2(pos.x, 1.0 - pos.y);
        gl_Position = vec4(pos * 2.0 - 1.0, 0.0, 1.0);
      }`));
    gl.attachShader(this.#program, shader(gl.FRAGMENT_SHADER, `
      #ifdef GL_FRAGMENT_PRECISION_HIGH
      precision highp float;
      #else
      precision mediump float;
      #endif
      uniform sampler2D tex;
      varying vec2 uv;
      void main() {
        vec4 t = texture2D(tex, uv);
        gl_FragColor = vec4(t.rgb * t.a, t.a);
      }`));
    gl.bindAttribLocation(this.#program, 0, "pos");
    gl.linkProgram(this.#program);
    this.#buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.#buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
  }

  // Draws the frame in `pixels`, of which rows `from` to `to` have changed
  // since the last one of this size.
  draw(pixels, width, height, from, to) {
    const gl = this.#gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (this.#size[0] !== width || this.#size[1] !== height) {
      gl.deleteTexture(this.#texture);
      this.#texture = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.#texture);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.NEAREST);
      for (const name of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, name, gl.CLAMP_TO_EDGE);
      this.#size = [width, height];
    }
    gl.bindTexture(gl.TEXTURE_2D, this.#texture);
    if (to > from) {
      const rows = pixels.subarray(from * width * 4, to * width * 4);
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, from, width, to - from, gl.RGBA, gl.UNSIGNED_BYTE, rows);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, width, height);
    for (const what of [gl.BLEND, gl.SCISSOR_TEST, gl.DITHER, gl.DEPTH_TEST, gl.CULL_FACE]) gl.disable(what);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(this.#program);
    gl.uniform1i(gl.getUniformLocation(this.#program, "tex"), 0);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.#buffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  // The texture's rows are as they were made: nothing has been drawn.
  forget() {
    this.#size = [0, 0];
  }

  close() {
    const gl = this.#gl;
    gl.deleteTexture(this.#texture);
    gl.deleteProgram(this.#program);
    gl.deleteBuffer(this.#buffer);
  }
}

// An update given as an object, as the JSON serialisation's element.
function updateElement({ at, reset, strings = {}, set = [] }) {
  const attrs = {};
  if (at !== undefined && at !== null) attrs.at = String(at);
  if (reset) attrs.reset = "true";
  const children = [];
  for (const [key, value] of Object.entries(strings)) {
    const texts = typeof value === "object" && value !== null ? Object.entries(value) : [[null, value]];
    for (const [lang, text] of texts) {
      const s = { element: "s", attrs: lang === null ? { key } : { key, "xml:lang": lang } };
      // The serialisation leaves `text` out when there is none.
      if (String(text).trim() !== "") s.text = String(text);
      children.push(s);
    }
  }
  for (const { ref, attr, value } of set) {
    children.push({ element: "set", attrs: { ref, attr, value: String(value) } });
  }
  const element = { element: "update", namespace: "urn:x-golf:0.1" };
  if (Object.keys(attrs).length) element.attrs = attrs;
  if (children.length) element.children = children;
  return element;
}

export class GolfPlayer {
  #renderer;
  #x;
  #handle;
  #video;
  #canvas;
  #context = null; // the canvas's "2d" context, when the processor draws on it
  #gl = null; // or its WebGL context
  #glNumber = 0; // what the module calls that context
  #gpu = null; // what the chip says it is, when it can composite frames
  #refused = false; // the chip could not draw this document: the processor does
  #blitter = null; // puts frames the processor drew on the WebGL canvas
  #onRestored = null;
  #base = null;
  #lang = "";
  #fetched = new Set();
  #ready = false;
  #size = [0, 0];
  #drawn = null; // the rectangle on the canvas that has pixels in it
  #lastTime = -1;
  #generation = 0;
  #preparing = null; // the newest prepare's promise
  #observer;
  #frameRequest = null;
  #closed = false;
  #maxPixels;
  #layer = null; // holds the <a> elements, or null when links are off
  #anchors = []; // one per link on screen, in paint order
  #linksText = null; // what the module last said the links are
  #pointed = null; // the <a> under the pointer
  #focused = null; // the <a> with the focus
  #hot = null; // whichever of those two the viewer used last
  #hoverStale = false; // the module has to be told the hover again
  #rebuilding = false; // the <a> elements are being replaced
  #onLink;

  /**
   * @param {GolfRenderer} renderer
   * @param {HTMLVideoElement} video
   * @param {HTMLCanvasElement} canvas  laid over the video by the page
   * @param {{maxPixels?: number, links?: boolean, onLink?: Function, webgl?: boolean|number}} options
   *   `maxPixels` caps the canvas's size, for slow devices; `links: false`
   *   turns links off; `onLink` is asked before a link is followed;
   *   `webgl: false` keeps the graphics chip out of it, and 1 or 2 names
   *   the only version of WebGL to try
   */
  constructor(renderer, video, canvas, { maxPixels = 3840 * 2160, links = true, onLink = null, webgl = true } = {}) {
    this.#renderer = renderer;
    this.#x = renderer.exports;
    this.#handle = this.#x.golf_player_new();
    this.#video = video;
    this.#canvas = canvas;
    if (webgl) this.#startGl(webgl);
    if (!this.#gl) this.#context = canvas.getContext("2d");
    this.#maxPixels = maxPixels;
    this.#onLink = onLink;
    if (links) {
      this.#layer = document.createElement("div");
      this.#layer.style.cssText = "position:absolute;overflow:hidden;pointer-events:none";
      canvas.after(this.#layer);
    }
    this.#observer = new ResizeObserver(() => this.#resized());
    this.#observer.observe(canvas);
    this.#watch(video);
  }

  /**
   * What the graphics chip compositing the frames says it is, or null when
   * the processor draws the whole picture.
   */
  get gpu() {
    return this.#refused ? null : this.#gpu;
  }

  // Takes a WebGL context from the canvas, if it will give one, and hands
  // it to the module. A canvas gives only one kind of context, so from
  // here on everything goes through this one, whoever draws the frame.
  #startGl(webgl) {
    const canvas = this.#canvas;
    const names = webgl === 1 ? ["webgl"] : webgl === 2 ? ["webgl2"] : ["webgl2", "webgl"];
    const wanted = { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false };
    for (const name of names) {
      this.#gl = canvas.getContext(name, wanted);
      if (this.#gl) break;
    }
    if (!this.#gl) return;
    this.#giveGl();
    // The browser can take a context away, and give it back empty.
    canvas.addEventListener("webglcontextlost", GolfPlayer.#keep);
    this.#onRestored = () => {
      if (this.#closed) return;
      const old = this.#glNumber;
      this.#giveGl();
      this.#renderer.removeContext(old);
      this.#drawn = null;
      this.#redraw();
    };
    canvas.addEventListener("webglcontextrestored", this.#onRestored);
  }

  static #keep = (event) => event.preventDefault();

  // Has the module make its compositor on the context, as it is now.
  #giveGl() {
    this.#blitter = new Blitter(this.#gl);
    this.#glNumber = this.#renderer.addContext(this.#gl);
    const ok = this.#x.golf_gl_start(this.#handle, this.#glNumber);
    this.#gpu = ok ? this.#text() : null;
  }

  /** Loads a document. Resolves once the first frame can be drawn. */
  async open(url, { lang = "" } = {}) {
    const base = new URL(url, document.baseURI);
    const source = await this.#get(base);
    this.#ready = false;
    this.#base = null;
    const ok = this.#renderer.with(source, (ptr, len) => this.#x.golf_open(this.#handle, ptr, len));
    if (!ok) throw new Error(`${url}: ${this.#text()}`);
    this.#base = base;
    this.#fetched.clear();
    this.#lang = lang;
    await this.#prepare();
  }

  /** The document's languages, its default first. */
  get languages() {
    this.#x.golf_languages(this.#handle);
    const text = this.#text();
    return text ? text.split("\n") : [];
  }

  get language() {
    return this.#lang;
  }

  /** Switches language. The video is not touched. */
  async setLanguage(lang) {
    this.#lang = lang;
    await this.#prepare();
  }

  /**
   * Takes a live update: text holding an `<update>` or `<updates>` in
   * either serialisation, or an object
   * `{ at?, reset?, strings?: { key: text | { lang: text } }, set?: [{ ref, attr, value }] }`.
   * Throws when the update cannot be applied; nothing is changed then.
   */
  update(update) {
    if (!this.#base) throw new Error("golf: no document is open");
    const text = typeof update === "string" ? update : JSON.stringify(updateElement(update));
    // With no frame drawn yet, the update holds from where the video is.
    const ticks = this.#lastTime >= 0 ? this.#lastTime : Math.round(this.#video.currentTime * TICKS);
    const ok = this.#renderer.with(encoder.encode(text), (ptr, len) =>
      this.#x.golf_update(this.#handle, ptr, len, ticks, TICKS),
    );
    if (!ok) throw new Error(`golf: ${this.#text()}`);
    this.#redraw();
  }

  /** Moves the player to another video element showing the same programme. */
  setVideo(video) {
    this.#unwatch();
    this.#video = video;
    this.#watch(video);
    this.draw();
  }

  /** Draws the frame for the video's current time. */
  draw(time = this.#video.currentTime) {
    if (!this.#ready || this.#closed) return;
    this.#render(Math.round(time * TICKS));
  }

  #render(ticks) {
    if (ticks === this.#lastTime) return;
    const result = this.#x.golf_render(this.#handle, ticks, TICKS);
    if (!result) {
      console.error(`golf: ${this.#text()}`);
      return;
    }
    this.#lastTime = ticks;
    // 2: the picture is the one already on the canvas.
    if (result === 2) return;
    // 3: the chip has put it there. 1: the processor drew it, which on a
    // canvas the chip was to draw on means the chip could not.
    this.#refused = result === 1;
    if (result === 1) this.#put();
    // Links move only when the picture changes.
    this.#updateLinks(ticks);
  }

  // Copies the frame the module drew to the canvas.
  #put() {
    const [x0, y0, x1, y1] = [0, 1, 2, 3].map((edge) => this.#x.golf_dirty(this.#handle, edge));
    const now = x1 > x0 && y1 > y0 ? [x0, y0, x1, y1] : null;
    // Put back every pixel that had something last time or has now:
    // putImageData replaces pixels, so this also clears what has gone.
    const was = this.#drawn;
    const area = now && was
      ? [Math.min(now[0], was[0]), Math.min(now[1], was[1]), Math.max(now[2], was[2]), Math.max(now[3], was[3])]
      : now ?? was;
    this.#drawn = now;
    if (!area) return;
    const [width, height] = this.#size;
    if (this.#gl) {
      const frame = this.#renderer.bytes(this.#x.golf_pixels(this.#handle), this.#x.golf_pixels_len(this.#handle));
      this.#blitter.draw(frame, width, height, area[1], area[3]);
      return;
    }
    const pixels = new Uint8ClampedArray(
      this.#x.memory.buffer,
      this.#x.golf_pixels(this.#handle),
      this.#x.golf_pixels_len(this.#handle),
    );
    this.#context.putImageData(
      new ImageData(pixels, width, height),
      0, 0, area[0], area[1], area[2] - area[0], area[3] - area[1],
    );
  }

  close() {
    this.#closed = true;
    this.#unwatch();
    this.#observer.disconnect();
    this.#layer?.remove();
    this.#x.golf_player_free(this.#handle);
    if (this.#gl) {
      this.#canvas.removeEventListener("webglcontextlost", GolfPlayer.#keep);
      this.#canvas.removeEventListener("webglcontextrestored", this.#onRestored);
      this.#blitter.close();
      this.#renderer.removeContext(this.#glNumber);
    }
  }

  // Draws the current frame again, after the hover has changed.
  #redraw() {
    if (!this.#ready || this.#closed || this.#lastTime < 0) return;
    const ticks = this.#lastTime;
    this.#lastTime = -1;
    this.#render(ticks);
  }

  // Makes the <a> elements match the links on the frame.
  #updateLinks(ticks) {
    const layer = this.#layer;
    if (!layer) return;
    if (!this.#x.golf_links(this.#handle, ticks, TICKS)) {
      console.error(`golf: ${this.#text()}`);
      return;
    }
    const text = this.#text();
    if (text === this.#linksText && !this.#hoverStale) return;
    this.#linksText = text;
    const links = JSON.parse(text);

    const canvas = this.#canvas;
    layer.style.left = `${canvas.offsetLeft}px`;
    layer.style.top = `${canvas.offsetTop}px`;
    layer.style.width = `${canvas.clientWidth}px`;
    layer.style.height = `${canvas.clientHeight}px`;

    // While the same links stay on screen their elements are kept, so the
    // focus stays where it is as they move.
    const names = links.map(identity);
    const same = names.length === this.#anchors.length
      && names.every((name, i) => name === this.#anchors[i].golfName);
    if (!same) {
      const find = (old) => {
        const i = old ? names.indexOf(old.golfName) : -1;
        return i < 0 ? null : i;
      };
      const [pointed, focused, hot] = [find(this.#pointed), find(this.#focused), find(this.#hot)];
      layer.replaceChildren();
      this.#anchors = links.map((link, i) => this.#anchor(link, names[i]));
      layer.append(...this.#anchors);
      const at = (i) => (i === null ? null : this.#anchors[i]);
      this.#pointed = at(pointed);
      this.#focused = null;
      this.#rebuilding = true;
      at(focused)?.focus({ preventScroll: true }); // sets #focused
      this.#rebuilding = false;
      this.#hot = at(hot);
      // The module counts links by their place in the list, which is new.
      this.#hoverStale = true;
    }

    const scale = canvas.clientWidth / this.#size[0];
    links.forEach((link, i) => {
      const a = this.#anchors[i];
      const corners = [0, 2, 4, 6].map((n) => [link.corners[n] * scale, link.corners[n + 1] * scale]);
      const xs = corners.map((c) => c[0]);
      const ys = corners.map((c) => c[1]);
      const [left, top] = [Math.min(...xs), Math.min(...ys)];
      a.golfLink = link;
      a.golfCorners = corners;
      a.style.left = `${left}px`;
      a.style.top = `${top}px`;
      a.style.width = `${Math.max(...xs) - left}px`;
      a.style.height = `${Math.max(...ys) - top}px`;
    });

    if (this.#hoverStale) {
      this.#hoverStale = false;
      this.#x.golf_hover(this.#handle, this.#anchors.indexOf(this.#hot));
      queueMicrotask(() => this.#redraw());
    }
  }

  #anchor(link, name) {
    const a = document.createElement("a");
    a.golfName = name;
    a.style.cssText = "position:absolute;display:block;pointer-events:auto";
    if (link.address !== undefined) {
      a.href = link.address;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
    } else {
      a.href = `#t=${link.time}`;
    }
    a.setAttribute("aria-label", link.label ?? link.address ?? `Skip to ${clock(link.time)}`);

    // An area that is turned or skewed is smaller than the element's box.
    const over = (event) => {
      const box = this.#layer.getBoundingClientRect();
      return inside(a.golfCorners, event.clientX - box.left, event.clientY - box.top);
    };
    const point = (event) => {
      const on = over(event);
      a.style.cursor = on ? "pointer" : "default";
      if (on && this.#pointed !== a) {
        this.#pointed = a;
        this.#setHot(a);
      } else if (!on && this.#pointed === a) {
        this.#pointed = null;
        if (this.#hot === a) this.#setHot(this.#focused);
      }
    };
    a.addEventListener("pointerenter", point);
    a.addEventListener("pointermove", point);
    a.addEventListener("pointerleave", () => {
      if (this.#pointed !== a) return;
      this.#pointed = null;
      if (this.#hot === a) this.#setHot(this.#focused);
    });
    a.addEventListener("focus", () => {
      this.#focused = a;
      this.#setHot(a);
    });
    a.addEventListener("blur", () => {
      if (this.#focused !== a) return;
      this.#focused = null;
      if (this.#hot === a) this.#setHot(this.#pointed);
    });
    a.addEventListener("click", (event) => {
      const { label, address, time } = a.golfLink;
      // `detail` is 0 for a click made with the keyboard.
      const missed = event.detail > 0 && !over(event);
      if (missed || this.#onLink?.({ label, address, time }) === false) {
        event.preventDefault();
        return;
      }
      if (time !== undefined) {
        event.preventDefault();
        this.#video.currentTime = time;
      }
    });
    return a;
  }

  #setHot(a) {
    if (this.#hot === a) return;
    this.#hot = a;
    if (!this.#ready || this.#closed || this.#rebuilding) return;
    this.#x.golf_hover(this.#handle, this.#anchors.indexOf(a));
    this.#redraw();
  }

  #text() {
    const ptr = this.#x.golf_text(this.#handle);
    return decoder.decode(this.#renderer.bytes(ptr, this.#x.golf_text_len(this.#handle)));
  }

  async #get(url) {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${url}: ${response.status}`);
    return new Uint8Array(await response.arrayBuffer());
  }

  #target() {
    const ratio = window.devicePixelRatio || 1;
    let width = Math.round(this.#canvas.clientWidth * ratio);
    let height = Math.round(this.#canvas.clientHeight * ratio);
    const over = Math.sqrt((width * height) / this.#maxPixels);
    if (over > 1) {
      width = Math.floor(width / over);
      height = Math.floor(height / over);
    }
    // A frame is a texture on the chip, which has a largest size.
    const most = this.#gl ? this.#gl.getParameter(this.#gl.MAX_TEXTURE_SIZE) || 0 : 0;
    const long = Math.max(width, height);
    if (most && long > most) {
      width = Math.floor((width * most) / long);
      height = Math.floor((height * most) / long);
    }
    return [width, height];
  }

  #resized() {
    const [width, height] = this.#target();
    if (this.#base && (width !== this.#size[0] || height !== this.#size[1])) {
      this.#prepare().catch((error) => console.error(error));
    }
  }

  // Prepares the scene for the canvas's size and the language. A prepare
  // that starts while another is under way takes over from it, and both
  // resolve when the newest has finished: the scene is drawn once, by that one.
  #prepare() {
    this.#preparing = this.#prepareOnce(++this.#generation);
    return this.#preparing;
  }

  // Fetches the fonts and images the module asks for, one at a time.
  async #prepareOnce(generation) {
    const [width, height] = this.#target();
    if (width === 0 || height === 0) return;
    const lang = encoder.encode(this.#lang);
    for (;;) {
      const result = this.#renderer.with(lang, (ptr, len) =>
        this.#x.golf_prepare(this.#handle, width, height, ptr, len),
      );
      if (result === 1) break;
      const said = this.#text();
      if (result !== 2) throw new Error(`golf: ${said}`);
      if (this.#fetched.has(said)) throw new Error(`golf: ${said} could not be used`);
      const data = await this.#get(new URL(said, this.#base));
      if (this.#closed) return;
      if (generation !== this.#generation) return this.#preparing;
      this.#fetched.add(said);
      const path = encoder.encode(said);
      this.#renderer.with(path, (p, pLen) =>
        this.#renderer.with(data, (d, dLen) =>
          this.#x.golf_add_resource(this.#handle, p, pLen, d, dLen),
        ),
      );
    }
    if (this.#canvas.width !== width || this.#canvas.height !== height) {
      this.#canvas.width = width;
      this.#canvas.height = height;
    } else if (this.#gl) {
      this.#gl.bindFramebuffer(this.#gl.FRAMEBUFFER, null);
      this.#gl.clearColor(0, 0, 0, 0);
      this.#gl.clear(this.#gl.COLOR_BUFFER_BIT);
    } else {
      this.#context.clearRect(0, 0, width, height);
    }
    this.#blitter?.forget();
    this.#size = [width, height];
    this.#drawn = null;
    this.#lastTime = -1;
    this.#linksText = null;
    this.#hoverStale = true;
    this.#ready = true;
    this.draw();
  }

  // Follows the video: every frame it presents where the browser can say
  // so, every animation frame otherwise.
  #watch(video) {
    const exact = "requestVideoFrameCallback" in video;
    const step = (_now, frame) => {
      if (this.#closed || video !== this.#video) return;
      this.draw(frameTime(video, frame));
      this.#frameRequest = exact
        ? video.requestVideoFrameCallback(step)
        : requestAnimationFrame(() => step());
    };
    this.#frameRequest = exact
      ? video.requestVideoFrameCallback(step)
      : requestAnimationFrame(() => step());
    this.#onSeek = () => this.draw();
    video.addEventListener("seeked", this.#onSeek);
  }

  #onSeek = null;

  #unwatch() {
    const video = this.#video;
    if (this.#frameRequest !== null) {
      if ("cancelVideoFrameCallback" in video) video.cancelVideoFrameCallback(this.#frameRequest);
      else cancelAnimationFrame(this.#frameRequest);
    }
    video.removeEventListener("seeked", this.#onSeek);
  }
}
