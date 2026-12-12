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
// Not done yet: blend modes other than `normal` need the video's pixels,
// and are drawn as `normal`.

const TICKS = 90000; // per second: every common frame rate divides it

/** The WebAssembly module. One can serve any number of players. */
export class GolfRenderer {
  #exports;

  constructor(instance) {
    this.#exports = instance.exports;
  }

  static async load(url) {
    const response = fetch(url);
    let result;
    try {
      result = await WebAssembly.instantiateStreaming(response, {});
    } catch {
      // Servers that do not send application/wasm.
      result = await WebAssembly.instantiate(await (await fetch(url)).arrayBuffer(), {});
    }
    return new GolfRenderer(result.instance);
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

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export class GolfPlayer {
  #renderer;
  #x;
  #handle;
  #video;
  #canvas;
  #context;
  #base = null;
  #lang = "";
  #fetched = new Set();
  #ready = false;
  #size = [0, 0];
  #drawn = null; // the rectangle on the canvas that has pixels in it
  #lastTime = -1;
  #generation = 0;
  #observer;
  #frameRequest = null;
  #closed = false;
  #maxPixels;

  /**
   * @param {GolfRenderer} renderer
   * @param {HTMLVideoElement} video
   * @param {HTMLCanvasElement} canvas  laid over the video by the page
   * @param {{maxPixels?: number}} options  a cap on the canvas's size, for slow devices
   */
  constructor(renderer, video, canvas, { maxPixels = 3840 * 2160 } = {}) {
    this.#renderer = renderer;
    this.#x = renderer.exports;
    this.#handle = this.#x.golf_player_new();
    this.#video = video;
    this.#canvas = canvas;
    this.#context = canvas.getContext("2d");
    this.#maxPixels = maxPixels;
    this.#observer = new ResizeObserver(() => this.#resized());
    this.#observer.observe(canvas);
    this.#watch(video);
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
    const ticks = Math.round(time * TICKS);
    if (ticks === this.#lastTime) return;
    const result = this.#x.golf_render(this.#handle, ticks, TICKS);
    if (!result) {
      console.error(`golf: ${this.#text()}`);
      return;
    }
    this.#lastTime = ticks;
    // 2: the picture is the one already on the canvas.
    if (result === 2) return;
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
    this.#x.golf_player_free(this.#handle);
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
    return [width, height];
  }

  #resized() {
    const [width, height] = this.#target();
    if (this.#base && (width !== this.#size[0] || height !== this.#size[1])) {
      this.#prepare().catch((error) => console.error(error));
    }
  }

  // Prepares the scene for the canvas's size and the language, fetching
  // the fonts and images the module asks for, one at a time.
  async #prepare() {
    const generation = ++this.#generation;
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
      if (generation !== this.#generation || this.#closed) return;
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
    } else {
      this.#context.clearRect(0, 0, width, height);
    }
    this.#size = [width, height];
    this.#drawn = null;
    this.#lastTime = -1;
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
