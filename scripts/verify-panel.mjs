import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const fixture = join(root, "client", "fixtures", "room.json");

function still(args) {
  return spawnSync(
    "cargo",
    ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
    { cwd: root, encoding: "utf8", env: { ...process.env, CARGO_TERM_COLOR: "never" } },
  );
}

function fail(result, message) {
  console.error(message);
  if (result) {
    console.error(result.stdout);
    console.error(result.stderr);
  }
  process.exit(result && result.status ? result.status : 1);
}

function presence(state, event, ms) {
  const result = still(["--presence", state, event, String(ms)]);
  if (result.status !== 0) fail(result, `presence ${state} ${event} ${ms} failed`);
  return result.stdout.trim();
}

const slow = presence("panel", "click", 800);
const fast = presence("panel", "click", 200);
if (slow !== "tucked") fail(null, `a slow second click promoted to ${slow}`);
if (fast !== "window") fail(null, `a fast second click stayed ${fast}`);
if (slow === fast) fail(null, "the double-click interval was ignored");
console.log("negative control rejected");

const steps = [
  ["tucked", "click", 0, "panel"],
  ["panel", "outside", 10, "tucked"],
  ["panel", "escape", 10, "tucked"],
  ["window", "close", 0, "tucked"],
  ["window", "click", 0, "window"],
  ["panel", "click", 500, "window"],
  ["panel", "click", 501, "tucked"],
];
for (const [state, event, ms, expect] of steps) {
  const got = presence(state, event, ms);
  if (got !== expect) fail(null, `${state} ${event} ${ms} became ${got}, wanted ${expect}`);
}

function readPpm(path) {
  const buf = readFileSync(path);
  const header = buf.toString("latin1").match(/^P6\n(\d+) (\d+)\n255\n/);
  if (!header) fail(null, `ppm header missing in ${path}`);
  const w = Number(header[1]);
  const h = Number(header[2]);
  const raw = buf.subarray(header[0].length);
  if (raw.length !== w * h * 3) fail(null, `ppm size ${raw.length} is not ${w}x${h}`);
  return { w, h, raw };
}

function rgb(ppm, x, y) {
  if (x < 0 || y < 0 || x >= ppm.w || y >= ppm.h) fail(null, `pixel ${x},${y} is outside ${ppm.w}x${ppm.h}`);
  const i = (y * ppm.w + x) * 3;
  return `${ppm.raw[i]},${ppm.raw[i + 1]},${ppm.raw[i + 2]}`;
}

const dir = mkdtempSync(join(tmpdir(), "still-panel-"));
const db = join(dir, "timeline.db");
const fullPpm = join(dir, "full.ppm");
const panelPpm = join(dir, "panel.ppm");
try {
  const full = still(["--fixture", fixture, "--db", db, "--window-frame", "0", "--window-ppm", fullPpm]);
  if (full.status !== 0) fail(full, "full frame failed");
  const panel = still(["--db", db, "--panel-frame", "0", "--panel-ppm", panelPpm]);
  if (panel.status !== 0) fail(panel, "panel frame failed");
  const proof = /^panel width=(\d+) height=(\d+) header=(\d+) composer=(\d+) body-from=(\d+)$/.exec(
    panel.stdout.trim(),
  );
  if (!proof) fail(panel, "panel proof missing");
  const header = Number(proof[3]);
  const composer = Number(proof[4]);
  const bodyFrom = Number(proof[5]);
  const fullImage = readPpm(fullPpm);
  const panelImage = readPpm(panelPpm);
  if (panelImage.w !== 320 || panelImage.h !== 420) fail(null, `panel is ${panelImage.w}x${panelImage.h}`);
  if (fullImage.h <= panelImage.h) fail(null, "the fixture room is not taller than the panel");
  if (!(bodyFrom > header)) fail(null, `body-from ${bodyFrom} did not move past the header`);
  if (rgb(panelImage, 8, 0) !== rgb(fullImage, 8, 0)) fail(null, "panel dropped the header");
  if (rgb(panelImage, 8, panelImage.h - 1) !== rgb(fullImage, 8, fullImage.h - 1)) {
    fail(null, "panel dropped the composer");
  }
  if (rgb(panelImage, 8, header) !== rgb(fullImage, 8, bodyFrom)) {
    fail(null, "panel body is not the row named by body-from");
  }
  if (rgb(panelImage, 8, header) === rgb(fullImage, 8, header)) {
    fail(null, "panel is showing the top of the thread");
  }
  const bodyRows = panelImage.h - header - composer;
  const tail = fullImage.h - composer - bodyRows;
  if (bodyFrom !== tail) fail(null, `body-from ${bodyFrom} is not the newest body row ${tail}`);
  console.log("panel verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
