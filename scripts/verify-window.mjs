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
    process.exit(result.status || 1);
  }
  process.exit(1);
}

function gifChanged(a, b) {
  return a.r !== b.r || a.g !== b.g || a.b !== b.b;
}

if (gifChanged({ r: 1, g: 2, b: 3 }, { r: 1, g: 2, b: 3 })) {
  console.error("negative control accepted identical gif frames");
  process.exit(1);
}
console.log("negative control rejected");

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

function photoLine(text) {
  const line = text.split("\n").find((row) => row.startsWith("photo-row "));
  const match = line && /^photo-row (\S+) caption=(.*) thumb=320x240 origin=(\d+),(\d+)$/.exec(line);
  if (!match) fail(null, `photo row missing\n${text}`);
  return { id: match[1], caption: match[2], x: Number(match[3]), y: Number(match[4]) };
}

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

const dir = mkdtempSync(join(tmpdir(), "still-window-"));
const db = join(dir, "timeline.db");
const firstPpm = join(dir, "frame0.ppm");
const secondPpm = join(dir, "frame1.ppm");
try {
  const dumped = still(["--fixture", fixture, "--db", db, "--dump", "--terminal", "halfblocks"]);
  if (dumped.status !== 0) fail(dumped, "fixture import failed");
  const transcriptPhoto = dumped.stdout.split("\n").find((row) => row.includes("\tPHOTO\t"));
  const transcriptCaption = transcriptPhoto && /caption=([^\t]*)/.exec(transcriptPhoto);
  if (!transcriptCaption) fail(dumped, "dump has no photo caption");
  if (!dumped.stdout.includes("$gif\tGIF")) fail(dumped, "dump has no gif row");
  if (dumped.stdout.includes("gif-frame") || dumped.stdout.includes("tick=")) {
    fail(dumped, "the terminal transcript advanced a gif frame");
  }

  const frame0 = still(["--db", db, "--window-frame", "0", "--window-ppm", firstPpm]);
  if (frame0.status !== 0) fail(frame0, "window frame 0 failed");
  const frame1 = still(["--db", db, "--window-frame", "1", "--window-ppm", secondPpm]);
  if (frame1.status !== 0) fail(frame1, "window frame 1 failed");

  const photo = photoLine(frame0.stdout);
  const gif0 = gifLine(frame0.stdout);
  const gif1 = gifLine(frame1.stdout);
  if (photo.caption !== transcriptCaption[1]) fail(frame0, "window caption is not the stored photo caption");
  if (photo.id !== "$photo") fail(frame0, "window photo is not the first stored photo");
  if (gif0.id !== "$gif" || gif0.tick !== 0 || gif1.tick !== 1) fail(frame1, "gif ticks did not advance");
  if (!gifChanged(gif0.rgb, gif1.rgb)) fail(frame1, "gif frames used the same color");

  const ppm0 = readPpm(firstPpm);
  const ppm1 = readPpm(secondPpm);
  if (ppm0.w !== 320 || ppm1.w !== 320) fail(null, "thumbnail width is not 320");
  if (photo.y + 239 >= ppm0.h) fail(null, "photo still is shorter than 240 rows");
  const top = at(ppm0, photo.x + 8, photo.y);
  const bottom = at(ppm0, photo.x + 8, photo.y + 239);
  if (top.r === bottom.r && top.g === bottom.g && top.b === bottom.b) {
    fail(null, "photo still is a flat rectangle");
  }
  const painted0 = at(ppm0, gif0.x, gif0.y);
  const painted1 = at(ppm1, gif1.x, gif1.y);
  if (painted0.r !== gif0.rgb.r || painted0.g !== gif0.rgb.g || painted0.b !== gif0.rgb.b) {
    fail(null, "frame 0 gif pixel was not painted");
  }
  if (!gifChanged(painted0, painted1)) fail(null, "painted gif frames match");
  console.log("window verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
