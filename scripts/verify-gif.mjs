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
  process.exit(1);
}

function gifChanged(a, b) {
  return a.r !== b.r || a.g !== b.g || a.b !== b.b;
}

if (gifChanged({ r: 200, g: 10, b: 10 }, { r: 200, g: 10, b: 10 })) {
  console.error("negative control accepted identical gif frames");
  process.exit(1);
}
console.log("negative control rejected");

function gifLine(text) {
  const line = text.split("\n").find((row) => row.startsWith("gif-frame "));
  const match = line && /^gif-frame (\S+) tick=(\d+) rgb=(\d+),(\d+),(\d+) origin=(\d+),(\d+)$/.exec(line);
  if (!match) fail(null, `gif frame missing\n${text}`);
  return {
    id: match[1],
    tick: Number(match[2]),
    rgb: { r: Number(match[3]), g: Number(match[4]), b: Number(match[5]) },
    x: Number(match[6]),
    y: Number(match[7]),
  };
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

function at(ppm, x, y) {
  if (x < 0 || y < 0 || x >= ppm.w || y >= ppm.h) fail(null, `pixel ${x},${y} is outside ${ppm.w}x${ppm.h}`);
  const i = (y * ppm.w + x) * 3;
  return { r: ppm.raw[i], g: ppm.raw[i + 1], b: ppm.raw[i + 2] };
}

const dir = mkdtempSync(join(tmpdir(), "still-gif-"));
const db = join(dir, "timeline.db");
const sample = join(dir, "party.gif");
const firstPpm = join(dir, "frame0.ppm");
const secondPpm = join(dir, "frame1.ppm");
try {
  const emitted = still(["--emit-sample-gif", sample]);
  if (emitted.status !== 0 || !emitted.stdout.includes("sample gif")) fail(emitted, "sample gif was not written");

  const bare = still(["--fixture", fixture, "--db", db, "--window-frame", "0"]);
  if (bare.status !== 0) fail(bare, "fixture window frame failed");
  const bareGif = gifLine(bare.stdout);
  if (bareGif.rgb.r !== 220 || bareGif.rgb.g !== 40 || bareGif.rgb.b !== 40) {
    fail(bare, "a GIF with no bytes left the flat red frame");
  }

  const dumped = still(["--db", db, "--gif", sample, "--dump", "--terminal", "halfblocks"]);
  if (dumped.status !== 0) fail(dumped, "gif dump failed");
  if (!dumped.stdout.includes("$gif\tGIF")) fail(dumped, "dump has no gif row");
  if (dumped.stdout.includes("tick=") || dumped.stdout.includes("gif-frame")) {
    fail(dumped, "the terminal transcript advanced a gif frame");
  }

  const frame0 = still(["--db", db, "--gif", sample, "--window-frame", "0", "--window-ppm", firstPpm]);
  if (frame0.status !== 0) fail(frame0, "decoded frame 0 failed");
  const frame1 = still(["--db", db, "--gif", sample, "--window-frame", "1", "--window-ppm", secondPpm]);
  if (frame1.status !== 0) fail(frame1, "decoded frame 1 failed");
  const gif0 = gifLine(frame0.stdout);
  const gif1 = gifLine(frame1.stdout);
  if (gif0.id !== "$gif" || gif0.tick !== 0 || gif1.tick !== 1) fail(frame1, "decoded ticks did not advance");
  if (gif0.rgb.r !== 200 || gif0.rgb.g !== 10 || gif0.rgb.b !== 10) fail(frame0, "frame 0 is not the decoded red");
  if (gif1.rgb.r !== 10 || gif1.rgb.g !== 10 || gif1.rgb.b !== 200) fail(frame1, "frame 1 is not the decoded blue");
  if (!gifChanged(gif0.rgb, gif1.rgb)) fail(frame1, "decoded frames used the same color");

  const ppm0 = readPpm(firstPpm);
  const ppm1 = readPpm(secondPpm);
  const painted0 = at(ppm0, gif0.x, gif0.y);
  const painted1 = at(ppm1, gif1.x, gif1.y);
  if (painted0.r !== 200 || painted0.g !== 10 || painted0.b !== 10) fail(null, "frame 0 pixel was not painted");
  if (painted1.r !== 10 || painted1.g !== 10 || painted1.b !== 200) fail(null, "frame 1 pixel was not painted");
  console.log("gif verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
