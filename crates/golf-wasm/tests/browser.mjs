// Checks the player in a real browser: that frames the graphics chip
// composites through WebGL are the frames the processor draws, and that the
// player carries on through what a page can do to it.
//
//   cargo build -p golf-wasm --target wasm32-unknown-unknown --profile wasm
//   node crates/golf-wasm/tests/browser.mjs /path/to/chrome
//
// Takes a Chromium-based browser, which it runs with no window and drives
// over its debugging port, and optionally the module's path. Needs Node 22
// or later, and nothing else. A browser with no graphics chip to use draws
// WebGL on the processor, which checks the same code.

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = new URL("../../../", import.meta.url).pathname;
const [chromePath, wasmPath = join(root, "target/wasm32-unknown-unknown/wasm/golf_wasm.wasm")] = process.argv.slice(2);
if (!chromePath || !existsSync(wasmPath)) {
  console.error("usage: node browser.mjs <chrome> [golf_wasm.wasm]   (build the module first)");
  process.exit(2);
}

// How far a WebGL frame may be from the processor's, as in golf-gl's own
// tests: a code value or two, with few samples beyond that and none far.
const TOLERANCE = 2;
const WORST = 8;
const BEYOND_IN_A_THOUSAND = 1;

const LINKS = `<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
  <head>
    <canvas width="1920" height="1080"/>
    <font id="f" family="Inter" weight="400" src="examples/fonts/Inter-Regular.woff2"/>
    <style id="chapter" font="f" size="60" fill="#FFFFFF" box="#000000AA" boxPadding="10 20" hoverStyle="chapter-hot"/>
    <style id="chapter-hot" fill="#FFD23F" box="#000000"/>
  </head>
  <body>
    <layer id="menu" begin="0s" dur="10s">
      <text style="chapter" x="200" y="300" link="#t=20s">Skip to twenty seconds</text>
      <text style="chapter" x="200" y="500" link="https://example.org/more">Read more</text>
    </layer>
    <layer id="part-2" begin="12s" dur="10s">
      <text style="chapter" x="200" y="300" link="#menu">Back to the menu</text>
    </layer>
  </body>
</golf>`;

const PAGE = `<!doctype html><meta charset="utf-8"><title>golf-player</title>
<style>body{margin:0}.wrap{position:relative}video,canvas{position:absolute;inset:0;width:100%;height:100%}</style>
<div id="stage"></div>
<script type="module">
import { GolfRenderer, GolfPlayer } from "./golf-player.js";
const renderer = await GolfRenderer.load("golf_wasm.wasm");
// A frame that is the same as the last is not drawn again, and a canvas
// read after the browser has shown it is empty unless it keeps its picture.
const get = HTMLCanvasElement.prototype.getContext;
HTMLCanvasElement.prototype.getContext = function (name, options) {
  return get.call(this, name, { ...options, preserveDrawingBuffer: true });
};
window.tick = (ms = 200) => new Promise((done) => setTimeout(done, ms));
// A player on a canvas of its own. \`taken\` takes the canvas's 2D context first.
const stand = (width, height, options, taken = false) => {
  const wrap = document.createElement("div");
  wrap.className = "wrap";
  wrap.style.cssText = "width:" + width + "px;height:" + height + "px";
  const video = document.createElement("video");
  const canvas = document.createElement("canvas");
  if (taken) canvas.getContext("2d");
  wrap.append(video, canvas);
  stage.append(wrap);
  const player = new GolfPlayer(renderer, video, canvas, options);
  return { player, canvas, wrap, links: () => [...wrap.querySelectorAll("a")] };
};
// The same, with a document open.
window.make = async (url, width, height, options, taken) => {
  const made = stand(width, height, options, taken);
  await made.player.open(url);
  return made;
};
// Opens a document on a canvas that changes size while the first of the
// document's fonts is on its way, draws a frame as soon as open() resolves,
// and says what is on the canvas.
window.resizedWhileOpening = async (url, width, height, options) => {
  const made = stand(width / 2, height / 2, options);
  const fetch = window.fetch;
  let held = false;
  window.fetch = async (...request) => {
    if (!held && !String(request[0]).endsWith(".gol")) {
      held = true;
      made.wrap.style.cssText = "width:" + width + "px;height:" + height + "px";
      // Observers hear of a size in the order they were made, so the
      // player has heard by the time this one does.
      await new Promise((measured) => new ResizeObserver(measured).observe(made.canvas));
    }
    return fetch(...request);
  };
  try {
    await made.player.open(url);
  } finally {
    window.fetch = fetch;
  }
  made.player.draw(3);
  const frame = grab(made);
  made.player.close();
  made.wrap.remove();
  return { held, filled: compare(frame, frame).filled, width: made.canvas.width };
};
// The canvas's picture, colour multiplied by alpha.
window.grab = ({ canvas }) => {
  const copy = document.createElement("canvas");
  copy.width = canvas.width;
  copy.height = canvas.height;
  const context = copy.getContext("2d", { willReadFrequently: true });
  context.drawImage(canvas, 0, 0);
  const data = context.getImageData(0, 0, copy.width, copy.height).data;
  for (let i = 0; i < data.length; i += 4) {
    for (let c = 0; c < 3; c++) data[i + c] = Math.round((data[i + c] * data[i + 3]) / 255);
  }
  return data;
};
window.compare = (a, b) => {
  let worst = 0, beyond = 0, filled = 0;
  for (let i = 0; i < a.length; i++) {
    const d = Math.abs(a[i] - b[i]);
    if (d > worst) worst = d;
    if (d > ${TOLERANCE}) beyond++;
    if (i % 4 === 3 && b[i]) filled++;
  }
  return { worst, beyond: (beyond * 1000) / a.length, filled };
};
// Two players on one document: \`a\` drawn by the processor, \`b\` as asked.
window.pair = async (url, width, height, options, taken) => {
  window.a = await make(url, width, height, { webgl: false });
  window.b = await make(url, width, height, options, taken);
};
window.both = (time) => {
  a.player.draw(time);
  b.player.draw(time);
  return compare(grab(a), grab(b));
};
window.done = () => {
  for (const { player, wrap } of [a, b]) {
    player.close();
    wrap.remove();
  }
};
window.ready = true;
</script>`;

const types = { html: "text/html", js: "text/javascript", wasm: "application/wasm", gol: "application/xml" };
const files = {
  "/page.html": () => PAGE,
  "/links.gol": () => LINKS,
  "/hdr.gol": () => LINKS.replace('profile="core"', 'profile="full" colourSpace="rec2020-pq"'),
  "/golf_wasm.wasm": () => readFileSync(wasmPath),
  "/golf-player.js": () => readFileSync(join(root, "crates/golf-wasm/web/golf-player.js")),
};
const server = createServer((request, response) => {
  const path = decodeURIComponent(request.url.split("?")[0]);
  const local = join(root, path);
  const inExamples = path.startsWith("/examples/") && !path.includes("..") && existsSync(local) && statSync(local).isFile();
  const data = files[path]?.() ?? (inExamples ? readFileSync(local) : null);
  if (data === null) {
    response.writeHead(404).end();
    return;
  }
  response.writeHead(200, { "Content-Type": types[path.split(".").pop()] ?? "application/octet-stream" }).end(data);
});
await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
const site = `http://127.0.0.1:${server.address().port}`;

const profile = mkdtempSync(join(tmpdir(), "golf-browser-"));
const chrome = spawn(chromePath, [
  "--headless", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-sandbox",
  "--window-size=1400,900", "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist",
  "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });

let failed = 0;
try {
  // The browser says where it is listening.
  const port = await new Promise((found, gaveUp) => {
    let said = "";
    chrome.stderr.on("data", (chunk) => {
      said += chunk;
      const at = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//.exec(said);
      if (at) found(at[1]);
    });
    chrome.on("exit", () => gaveUp(new Error(`the browser stopped: ${said.slice(0, 400)}`)));
    setTimeout(() => gaveUp(new Error("the browser did not start")), 30000);
  });
  const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const socket = new WebSocket(pages.find((page) => page.type === "page").webSocketDebuggerUrl);
  await new Promise((open) => (socket.onopen = open));
  const waiting = new Map();
  let sent = 0;
  socket.onmessage = (message) => {
    const data = JSON.parse(message.data);
    if (data.id) waiting.get(data.id)(data);
  };
  const send = (method, params = {}) =>
    new Promise((answer) => {
      waiting.set(++sent, answer);
      socket.send(JSON.stringify({ id: sent, method, params }));
    });
  // Runs an expression in the page and returns its value.
  const run = async (expression) => {
    const { result } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails).slice(0, 600));
    return result.result.value;
  };
  const check = (name, ok, got) => {
    if (!ok) failed++;
    console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : `  ${JSON.stringify(got)}`}`);
  };
  const close = (d) => d.worst <= WORST && d.beyond <= BEYOND_IN_A_THOUSAND && d.filled > 0;
  const same = (d) => d.worst <= 1 && d.filled > 0;
  const empty = (d) => d.worst === 0 && d.filled === 0;

  // A page with no window has not got the focus, and an element focused
  // in such a page hears nothing of it: have the browser act as if it had.
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await send("Page.navigate", { url: `${site}/page.html` });
  for (let tries = 0; tries < 150 && !(await run("window.ready === true").catch(() => false)); tries++) {
    await new Promise((wait) => setTimeout(wait, 200));
  }

  // open() resolves once the scene is ready for the canvas as it is by
  // then: a frame drawn straight after it is on the canvas.
  for (const webgl of [false, true]) {
    const first = await run(`resizedWhileOpening("examples/showcase.gol", 1280, 720, { webgl: ${webgl} })`);
    const ok = first.held && first.filled > 0 && first.width === 1280;
    check(`a frame straight after open(), ${webgl ? "the chip" : "the processor"}`, ok, first);
  }

  for (const webgl of [1, 2]) {
    const name = `WebGL ${webgl}`;
    const context = JSON.stringify(webgl === 2 ? "webgl2" : "webgl");

    // The examples, frame by frame.
    for (const example of ["workshop-vlog", "showcase", "live-score"]) {
      await run(`pair("examples/${example}.gol", 1280, 720, { webgl: ${webgl} })`);
      const chip = await run("b.player.gpu");
      if (example === "workshop-vlog") console.log(`     ${name}: ${chip}`);
      const frames = [];
      for (const time of [0.5, 2.2, 3, 4.7, 9, 15, 31]) frames.push(await run(`both(${time})`));
      const drawn = frames.filter((d) => d.filled > 0);
      check(`${name}: ${example} matches`, !!chip && drawn.length >= 4 && drawn.every(close), frames);
      await run("done()");
    }

    // A link with the focus is drawn with its hover style; then other frames, and another size.
    await run(`pair("links.gol", 960, 540, { webgl: ${webgl} })`);
    check(`${name}: links`, close(await run("both(2)")));
    let d = await run(`(async () => {
      window.plain = grab(b);
      a.links()[1].focus(); await tick(); const want = grab(a);
      b.links()[1].focus(); await tick();
      return { ...compare(want, grab(b)), changed: compare(plain, grab(b)).beyond };
    })()`);
    check(`${name}: hover`, close(d) && d.changed > 1, d);
    d = await run(`(async () => { b.links()[1].blur(); await tick(); return compare(plain, grab(b)); })()`);
    check(`${name}: hover gone`, d.worst === 0, d);
    check(`${name}: an empty frame`, empty((d = await run("both(11)"))), d);
    check(`${name}: the frame after it`, close((d = await run("both(13)"))), d);
    d = await run(`(async () => {
      for (const { wrap } of [a, b]) wrap.style.cssText = "width:800px;height:450px";
      await tick(400);
      return { ...compare(grab(a), grab(b)), width: b.canvas.width };
    })()`);
    check(`${name}: another size`, close(d) && d.width === 800, d);
    await run("done()");

    // A live update and another language.
    await run(`pair("examples/live-score.gol", 1280, 720, { webgl: ${webgl} })`);
    await run("both(3)");
    d = await run(`(() => {
      window.plain = grab(b);
      for (const { player } of [a, b]) player.update({ strings: { "home-score": "7" } });
      return { ...compare(grab(a), grab(b)), changed: compare(plain, grab(b)).beyond };
    })()`);
    check(`${name}: a live update`, close(d) && d.changed > 0, d);
    d = await run(`(async () => {
      for (const { player } of [a, b]) await player.setLanguage(a.player.languages[1]);
      await tick();
      return { ...compare(grab(a), grab(b)), changed: compare(plain, grab(b)).beyond };
    })()`);
    check(`${name}: another language`, close(d) && d.changed > 1, d);
    await run("done()");

    // The browser takes the context away and gives it back.
    await run(`pair("examples/showcase.gol", 1280, 720, { webgl: ${webgl} })`);
    await run("both(3)");
    d = await run(`(async () => {
      const gl = b.canvas.getContext(${context});
      const lose = gl.getExtension("WEBGL_lose_context");
      lose.loseContext(); await tick();
      const lost = gl.isContextLost();
      lose.restoreContext(); await tick(400);
      return { ...compare(grab(a), grab(b)), lost, chip: !!b.player.gpu };
    })()`);
    check(`${name}: a lost context, given back`, close(d) && d.lost && d.chip, d);
    check(`${name}: the frame after that`, close((d = await run("both(4.7)"))), d);
    await run("done()");
  }

  // What the chip does not composite the processor draws, onto the same canvas.
  await run(`(() => {
    const p = WebGLRenderingContext.prototype;
    window.real = [p.getExtension, p.getSupportedExtensions];
    p.getExtension = function (name) { return name === "EXT_sRGB" ? null : real[0].call(this, name); };
    p.getSupportedExtensions = function () { return real[1].call(this).filter((name) => name !== "EXT_sRGB"); };
  })()`);
  await run(`pair("examples/showcase.gol", 1280, 720, { webgl: 1 })`);
  const fallback = [];
  for (const time of [3, 4.7, 31, 3]) fallback.push(await run(`both(${time})`));
  const how = await run(`({ chip: b.player.gpu, webgl: !!b.canvas.getContext("webgl") })`);
  check("WebGL 1 without EXT_sRGB: the processor draws", how.chip === null && how.webgl && fallback.every(same), [how, fallback]);
  await run("done()");
  await run(`(() => { const p = WebGLRenderingContext.prototype; [p.getExtension, p.getSupportedExtensions] = real; })()`);

  // An HDR document is the processor's to draw, whatever the canvas.
  await run(`pair("hdr.gol", 960, 540, {})`);
  const hdr = [await run("both(2)"), await run("both(13)")];
  check("an HDR document: the processor draws", (await run("b.player.gpu")) === null && hdr.every(same), hdr);
  check("an HDR document: an empty frame", empty(await run("both(11)")));
  await run("done()");

  await run(`pair("examples/showcase.gol", 1280, 720, {}, true)`);
  let d = await run("both(3)");
  check("a canvas with a 2D context: the processor draws", (await run("b.player.gpu")) === null && same(d), d);
  await run("done()");
} catch (error) {
  console.log(`FAIL ${error.message}`);
  failed++;
} finally {
  chrome.kill();
  server.close();
  await new Promise((gone) => (chrome.exitCode === null ? chrome.on("exit", gone) : gone()));
  // The browser's other processes can outlive it by a moment, still writing.
  // What is left of it is not worth failing over.
  for (let tries = 0; ; tries++) {
    try {
      rmSync(profile, { recursive: true, force: true });
      break;
    } catch (error) {
      if (tries === 50) {
        console.error(`could not remove ${profile}: ${error.message}`);
        break;
      }
      await new Promise((wait) => setTimeout(wait, 100));
    }
  }
}
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
