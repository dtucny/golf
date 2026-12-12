// A GOLF overlay as an OGraf graphic: a web component that draws a GOLF
// document, frame by frame, with the reference renderer compiled to
// WebAssembly. Made for hosts that render off line and ask for each frame by
// its time, such as the Edit page of DaVinci Resolve.
//
// This file is the source. golf2ograf.py copies it into a template, putting
// the renderer, the document and its fonts and images where EMBEDDED is, so
// that the template is one script that reads nothing else.
//
// The host owns the element's registration: the class is the default export
// and is not defined here.

const EMBEDDED = /*@EMBEDDED@*/ null;

const DEFAULTS = { language: "", offset: 0, opacity: 1, file: "" };

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function decode(base64) {
  const text = atob(base64);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i += 1) bytes[i] = text.charCodeAt(i);
  return bytes;
}

// A frame rate as a fraction: 29.97 is 30000/1001, not 2997/100.
function rational(rate) {
  const value = Number(rate);
  if (!(value > 0) || !Number.isFinite(value)) return null;
  const whole = Math.round(value);
  if (Math.abs(value - whole) < 1e-6) return [whole, 1];
  const nominal = Math.round(value * 1.001);
  if (Math.abs(value - nominal / 1.001) < 0.01) return [nominal * 1000, 1001];
  return [Math.round(value * 1000), 1000];
}

/*@PICKER@*/
// Reading another document from disk, for templates built with a file
// picker. Whether the host lets a graphic read files is up to the host.

function locate(path) {
  const drive = /^[A-Za-z]:[\\/]/.test(path);
  const share = /^\\\\[^\\]/.test(path);
  if (drive || share || path.startsWith("/")) {
    const parts = path.replace(/\\/g, "/").split("/").map((part, index) =>
      drive && index === 0 ? part : encodeURIComponent(part),
    );
    const joined = parts.join("/");
    if (drive) return new URL(`file:///${joined}`);
    return new URL(share ? `file:${joined}` : `file://${joined}`);
  }
  return new URL(path, import.meta.url);
}

function read(url) {
  return new Promise((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open("GET", url);
    request.responseType = "arraybuffer";
    request.onload = () => {
      // A file: URL answers with status 0.
      if (request.response && (request.status === 0 || request.status === 200)) {
        resolve(new Uint8Array(request.response));
      } else {
        reject(new Error(`${url}: ${request.status}`));
      }
    };
    request.onerror = () => reject(new Error(`${url} could not be read`));
    request.send();
  });
}

async function pick(path) {
  const base = locate(path);
  const source = await read(base);
  const files = new Map();
  const text = decoder.decode(source);
  for (const match of text.matchAll(/<(?:font|image)\b[^>]*?\ssrc="([^"]*)"/g)) {
    const name = match[1].replace(/&amp;/g, "&");
    if (!files.has(name)) files.set(name, await read(new URL(name, base)));
  }
  return { source, files };
}
/*@END@*/

const STYLE = `
:host { position: absolute; inset: 0; display: block; pointer-events: none; }
canvas { position: absolute; inset: 0; width: 100%; height: 100%; display: block; }
.message {
  position: absolute; left: 4%; bottom: 6%; max-width: 92%; display: none;
  padding: 0.6em 0.9em; background: rgba(0, 0, 0, 0.8); color: #fff;
  font: 28px/1.3 "Segoe UI", "Helvetica Neue", Arial, sans-serif; white-space: pre-wrap;
}
`;

class GolfOverlay extends HTMLElement {
  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = STYLE;
    this._canvas = document.createElement("canvas");
    this._context = this._canvas.getContext("2d");
    this._message = document.createElement("div");
    this._message.className = "message";
    root.append(style, this._canvas, this._message);

    this._x = null; // the module's exports
    this._handle = 0;
    this._size = [1920, 1080];
    this._rate = null;
    this._baseState = { ...DEFAULTS };
    this._schedule = [];
    this._timestamp = 0;
    this._tried = null; // the file property last acted on
    this._opened = null; // and the one the open document came from
    this._files = new Map();
    this._language = null; // the language the scene is prepared for
    this._ready = false;
    this._drawn = null; // the rectangle of the canvas with pixels in it
  }

  // The eight methods of an OGraf graphic.

  async load(params) {
    const characteristics = params?.renderCharacteristics ?? {};
    const width = Math.round(characteristics.resolution?.width ?? window.innerWidth);
    const height = Math.round(characteristics.resolution?.height ?? window.innerHeight);
    this._size = [width > 0 ? width : 1920, height > 0 ? height : 1080];
    this._rate = rational(characteristics.frameRate);
    this._baseState = { ...DEFAULTS, ...(params?.data ?? {}) };
    this._canvas.width = this._size[0];
    this._canvas.height = this._size[1];
    try {
      if (!EMBEDDED) throw new Error("this file is a source: build a template with golf2ograf.py");
      const { instance } = await WebAssembly.instantiate(decode(EMBEDDED.wasm), {});
      this._x = instance.exports;
      this._handle = this._x.golf_player_new();
    } catch (error) {
      this._say(error.message);
      return { statusCode: 200 };
    }
    await this._drawAfterOpening();
    return { statusCode: 200 };
  }

  async dispose() {
    if (this._x && this._handle) this._x.golf_player_free(this._handle);
    this._x = null;
    this._handle = 0;
    this._ready = false;
    this.shadowRoot.replaceChildren();
    return { statusCode: 200 };
  }

  // The overlay is a pure timeline: every frame is drawn from its time, so
  // playing and stopping have nothing to do.
  async playAction() {
    return { statusCode: 200, currentStep: 0 };
  }

  async stopAction() {
    return { statusCode: 200 };
  }

  async updateAction(params) {
    this._baseState = { ...this._baseState, ...(params?.data ?? {}) };
    await this._drawAfterOpening();
    return { statusCode: 200 };
  }

  async customAction() {
    return { statusCode: 200 };
  }

  async goToTime(params) {
    this._timestamp = Number(params?.timestamp) || 0; // milliseconds
    // Only a scheduled change of file has anything to wait for here.
    if (this._file(this._data(this._schedule, this._timestamp)) !== this._tried) await this._drawAfterOpening();
    this._draw(this._data(this._schedule, this._timestamp), this._timestamp / 1000);
    return { statusCode: 200 };
  }

  async setActionsSchedule(params) {
    this._schedule = [...(params?.schedule ?? [])].sort((a, b) => a.timestamp - b.timestamp);
    await this._drawAfterOpening();
    return { statusCode: 200 };
  }

  // The rest is the graphic's own.

  // The properties in force at a time: the ones set in the inspector, then
  // every scheduled update up to that time, in order.
  _data(schedule, timestamp) {
    const data = { ...this._baseState };
    for (const entry of schedule) {
      if (entry.timestamp > timestamp) break;
      if (entry.action?.type === "updateAction") Object.assign(data, entry.action.params?.data ?? {});
    }
    return data;
  }

  _file(data) {
    return String(data.file ?? "").trim();
  }

  // Opens the document the properties in force name, and draws. Hosts send
  // properties with load(), with updateAction() and in the schedule.
  async _drawAfterOpening() {
    if (!this._x) return;
    const data = this._data(this._schedule, this._timestamp);
    if (this._file(data) !== this._tried) {
      this._tried = this._file(data);
      try {
        await this._open(this._tried);
      } catch (error) {
        this._say(error.message);
        return;
      }
    }
    this._redraw();
  }

  // Opens a document: the one inside for "", else a file.
  async _open(file) {
    this._ready = false;
    this._opened = null;
    let source;
    let files;
    if (file === "") {
      if (!EMBEDDED.document) throw new Error("Choose a GOLF file in the inspector.");
      source = encoder.encode(EMBEDDED.document);
      files = new Map(Object.entries(EMBEDDED.files).map(([name, data64]) => [name, decode(data64)]));
    } else {
      let picked = null;
      /*@PICKER@*/
      picked = await pick(file);
      /*@END@*/
      if (!picked) throw new Error("This template was built without a file picker.");
      ({ source, files } = picked);
    }
    if (!this._with(source, (ptr, len) => this._x.golf_open(this._handle, ptr, len))) {
      throw new Error(this._text());
    }
    this._files = files;
    this._language = null;
    this._opened = file;
  }

  // Prepares the scene for the output's size and a language, handing over
  // the fonts and images the renderer asks for.
  _prepare(language) {
    const [width, height] = this._size;
    const lang = encoder.encode(language);
    const given = new Set();
    for (;;) {
      const result = this._with(lang, (ptr, len) =>
        this._x.golf_prepare(this._handle, width, height, ptr, len),
      );
      if (result === 1) break;
      const said = this._text();
      if (result !== 2) throw new Error(said);
      const bytes = this._files.get(said);
      if (!bytes || given.has(said)) throw new Error(`${said} is missing or could not be used`);
      given.add(said);
      this._with(encoder.encode(said), (path, pathLen) =>
        this._with(bytes, (data, dataLen) =>
          this._x.golf_add_resource(this._handle, path, pathLen, data, dataLen),
        ),
      );
    }
    this._context.clearRect(0, 0, width, height);
    this._drawn = null;
    this._language = language;
    this._ready = true;
  }

  // Draws again at the time the host last asked for.
  _redraw() {
    this._draw(this._data(this._schedule, this._timestamp), this._timestamp / 1000);
  }

  // Draws the frame for a time in seconds, with the properties in force
  // then. Nothing here waits: the picture is on the canvas when this returns.
  _draw(data, seconds) {
    if (!this._x || this._opened === null) return;
    try {
      const language = String(data.language ?? "");
      if (!this._ready || language !== this._language) this._prepare(language);
      const opacity = Number(data.opacity);
      this._canvas.style.opacity = Number.isFinite(opacity) ? String(Math.min(Math.max(opacity, 0), 1)) : "1";
      const [num, den] = this._when(seconds, Number(data.offset) || 0);
      const result = this._x.golf_render(this._handle, num, den);
      if (!result) throw new Error(this._text());
      this._say("");
      if (result === 2) return; // the picture is the one on the canvas
      this._put();
    } catch (error) {
      this._ready = false;
      this._say(error.message);
    }
  }

  // The document's time for the host's time, as a fraction of a second.
  // The host's time is taken to the nearest frame of the timeline first, so
  // that a host that rounds its milliseconds cannot land a frame on the
  // wrong side of a cue. The start offset is taken to a whole frame too.
  _when(seconds, offset) {
    if (!this._rate) return [Math.round((seconds + offset) * 1000), 1000];
    const [rateNum, rateDen] = this._rate;
    const frame = Math.round((seconds * rateNum) / rateDen) + Math.round((offset * rateNum) / rateDen);
    return [frame * rateDen, rateNum];
  }

  // Copies the renderer's picture to the canvas: every pixel that had
  // something last time or has now, which also clears what has gone.
  _put() {
    const x = this._x;
    const [x0, y0, x1, y1] = [0, 1, 2, 3].map((edge) => x.golf_dirty(this._handle, edge));
    const now = x1 > x0 && y1 > y0 ? [x0, y0, x1, y1] : null;
    const was = this._drawn;
    const area = now && was
      ? [Math.min(now[0], was[0]), Math.min(now[1], was[1]), Math.max(now[2], was[2]), Math.max(now[3], was[3])]
      : now ?? was;
    this._drawn = now;
    if (!area) return;
    const [width, height] = this._size;
    const pixels = new Uint8ClampedArray(
      x.memory.buffer,
      x.golf_pixels(this._handle),
      x.golf_pixels_len(this._handle),
    );
    this._context.putImageData(
      new ImageData(pixels, width, height),
      0, 0, area[0], area[1], area[2] - area[0], area[3] - area[1],
    );
  }

  // Says what went wrong on the picture itself, where the editor will see it.
  _say(text) {
    this._message.textContent = text ? `GOLF: ${text}` : "";
    this._message.style.display = text ? "block" : "none";
    if (text) {
      this._context.clearRect(0, 0, this._size[0], this._size[1]);
      this._drawn = null;
    }
  }

  _text() {
    const x = this._x;
    const ptr = x.golf_text(this._handle);
    return decoder.decode(new Uint8Array(x.memory.buffer, ptr, x.golf_text_len(this._handle)));
  }

  // Calls `use(ptr, len)` with the bytes copied into the module.
  _with(bytes, use) {
    const x = this._x;
    const ptr = x.golf_alloc(bytes.length);
    new Uint8Array(x.memory.buffer, ptr, bytes.length).set(bytes);
    try {
      return use(ptr, bytes.length);
    } finally {
      x.golf_free(ptr, bytes.length);
    }
  }
}

export default GolfOverlay;
