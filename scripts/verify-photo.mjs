import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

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

function crc32(buf) {
  let c = ~0;
  for (const byte of buf) {
    c ^= byte;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const out = Buffer.alloc(8 + data.length + 4);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), 4 + body.length);
  return out;
}

// 4 by 3 RGB PNG: left two columns red, right two columns blue. Same 4:3 shape as the 320 by 240 still.
function thumbnailPng(left, right) {
  const w = 4;
  const h = 3;
  const raw = Buffer.alloc(h * (1 + w * 3));
  for (let y = 0; y < h; y++) {
    const row = y * (1 + w * 3);
    raw[row] = 0;
    for (let x = 0; x < w; x++) {
      const px = x < 2 ? left : right;
      raw.set(px, row + 1 + x * 3);
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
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
  return [ppm.raw[i], ppm.raw[i + 1], ppm.raw[i + 2]];
}

function photoOrigin(text) {
  const match = /^photo-row (\S+) caption=.* thumb=320x240 origin=(\d+),(\d+)$/m.exec(text);
  if (!match) fail(null, `photo row missing\n${text}`);
  return { x: Number(match[2]), y: Number(match[3]) };
}

const same = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
const RED = [200, 30, 30];
const BLUE = [30, 30, 200];

if (!same(RED, [200, 30, 30]) || same(RED, BLUE)) {
  console.error("negative control broke the color comparison");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-photo-"));
const db = join(dir, "timeline.db");
const png = join(dir, "thumb.png");
const bad = join(dir, "bad.png");
const barePpm = join(dir, "bare.ppm");
const photoPpm = join(dir, "photo.ppm");
const panelPpm = join(dir, "panel.ppm");
try {
  writeFileSync(png, thumbnailPng(RED, BLUE));
  writeFileSync(bad, Buffer.from("this is not an image"));

  const bare = still(["--fixture", fixture, "--db", db, "--window-frame", "0", "--window-ppm", barePpm]);
  if (bare.status !== 0) fail(bare, "bare window frame failed");
  const origin = photoOrigin(bare.stdout);
  const bareLeft = at(readPpm(barePpm), origin.x + 80, origin.y + 120);
  if (same(bareLeft, RED)) fail(bare, "the gradient already matched the thumbnail, so this check proves nothing");

  const withPhoto = still(["--db", db, "--photo", png, "--window-frame", "0", "--window-ppm", photoPpm]);
  if (withPhoto.status !== 0) fail(withPhoto, "window frame with --photo failed");
  const at2 = photoOrigin(withPhoto.stdout);
  if (at2.x !== origin.x || at2.y !== origin.y) fail(withPhoto, "the photo row moved");
  const ppm = readPpm(photoPpm);
  const left = at(ppm, at2.x + 80, at2.y + 120);
  const right = at(ppm, at2.x + 240, at2.y + 120);
  if (!same(left, RED)) fail(null, `left of the still is ${left}, not the thumbnail red`);
  if (!same(right, BLUE)) fail(null, `right of the still is ${right}, not the thumbnail blue`);

  const panel = still(["--db", db, "--photo", png, "--panel-frame", "0", "--panel-ppm", panelPpm]);
  if (panel.status !== 0) fail(panel, "panel with --photo failed");

  const plain = still(["--db", db, "--dump", "--terminal", "halfblocks"]);
  const dumped = still(["--db", db, "--photo", png, "--dump", "--terminal", "halfblocks"]);
  if (plain.status !== 0 || dumped.status !== 0) fail(dumped, "dump failed");
  if (plain.stdout !== dumped.stdout) fail(dumped, "--photo changed the transcript text");

  const refused = still(["--db", db, "--photo", bad, "--window-frame", "0"]);
  if (refused.status === 0) fail(refused, "bytes that are not an image were accepted");
  const missing = still(["--db", db, "--photo", join(dir, "nope.png"), "--window-frame", "0"]);
  if (missing.status === 0) fail(missing, "a missing photo file was accepted");
  console.log("photo verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
