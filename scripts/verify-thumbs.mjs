import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const TOKEN = "thumb-secret-token";

function still(args) {
  return new Promise((resolve) => {
    const child = spawn(
      "cargo",
      ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
      { cwd: root, env: { ...process.env, CARGO_TERM_COLOR: "never" } },
    );
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("close", (status) => resolve({ status: status ?? 1, stdout, stderr }));
  });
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

function photo(id, content) {
  return {
    type: "m.room.message",
    event_id: `$${id}`,
    room_id: "!room:local",
    sender: "@a:local",
    origin_server_ts: 1,
    content: { msgtype: "m.image", body: `${id}.png`, ...content },
  };
}

const events = [
  photo("one", { url: "mxc://local/one" }),
  photo("two", { url: "mxc://local/two" }),
  photo("gone", { url: "mxc://local/gone" }),
  photo("once", { url: "mxc://local/once", "com.beeper.view_limited": { type: "once" } }),
  photo("locked", { file: { url: "mxc://local/locked", hashes: { sha256: "AAAA" } } }),
  photo("hostile", { url: "mxc://local/../../../v3/account/whoami" }),
];

// The server would happily serve every id, so a missing request is the client's decision.
const requests = [];
const server = http.createServer((req, res) => {
  requests.push({ url: req.url, auth: req.headers.authorization });
  if (req.url.includes("/gone")) {
    res.writeHead(404).end();
    return;
  }
  const body = req.url.includes("/one?") ? thumbnailPng(RED, RED) : thumbnailPng(BLUE, BLUE);
  // No content-length on the second photo: node then answers chunked.
  if (req.url.includes("/one?")) res.setHeader("Content-Length", body.length);
  res.write(body.subarray(0, 20));
  res.end(body.subarray(20));
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;

const dir = mkdtempSync(join(tmpdir(), "still-thumbs-"));
const fixture = join(dir, "room.json");
const db = join(dir, "timeline.db");
const cache = `${db}.thumbs`;
const ppmPath = join(dir, "out.ppm");
const home = ["--homeserver", base, "--token", TOKEN];

async function colors(args) {
  const run = await still(["--db", db, "--window-frame", "0", "--window-ppm", ppmPath, ...args]);
  if (run.status !== 0) fail(run, "window frame failed");
  const origin = photoOrigin(run.stdout);
  const ppm = readPpm(ppmPath);
  // The second photo is a 96 by 64 card under its own 16 pixel row.
  return { run, big: at(ppm, origin.x + 160, origin.y + 120), card: at(ppm, 8 + 48, origin.y + 240 + 16 + 32) };
}

try {
  writeFileSync(fixture, JSON.stringify(events));
  const bare = await colors(["--fixture", fixture]);
  if (same(bare.big, RED) || same(bare.card, BLUE)) fail(bare.run, "the gradient already matched");
  if (requests.length !== 0 || existsSync(cache)) fail(bare.run, "no homeserver was given, but something was fetched");
  console.log("negative control rejected");

  const dump = await still(["--db", db, "--dump", "--terminal", "halfblocks", ...home]);
  if (dump.status !== 0 || requests.length !== 0) fail(dump, "a text dump fetched thumbnails");

  const fetched = await colors(home);
  if (!same(fetched.big, RED)) fail(fetched.run, `first photo is ${fetched.big}`);
  if (!same(fetched.card, BLUE)) fail(fetched.run, `second photo is ${fetched.card}`);
  if (!fetched.run.stderr.includes("2 thumbnail(s) not fetched")) fail(fetched.run, "the failures were not reported");
  const want = ["gone", "one", "two"].map(
    (id) => `/_matrix/client/v1/media/thumbnail/local/${id}?width=320&height=240&method=scale`,
  );
  const got = requests.map((request) => request.url).sort();
  if (JSON.stringify(got) !== JSON.stringify(want)) fail(null, `requests were ${got.join(" ")}`);
  if (requests.some((request) => request.auth !== `Bearer ${TOKEN}`)) fail(null, "a request had no bearer");

  const names = readdirSync(cache);
  if (names.length !== 2 || names.some((name) => !/^[0-9a-f]{64}$/.test(name))) fail(null, `cache holds ${names}`);
  if ((statSync(cache).mode & 0o777) !== 0o700) fail(null, "cache directory is not private");
  for (const name of names) {
    if ((statSync(join(cache, name)).mode & 0o777) !== 0o600) fail(null, "cache file is not private");
  }
  for (const path of [db, ...names.map((name) => join(cache, name))]) {
    if (readFileSync(path).includes(TOKEN)) fail(null, `${path} holds the access token`);
  }

  requests.length = 0;
  const offline = await colors([]);
  if (!same(offline.big, RED) || !same(offline.card, BLUE)) fail(offline.run, "the cache did not answer offline");
  const again = await colors(home);
  if (requests.length !== 1 || !requests[0].url.includes("/gone")) fail(again.run, "a cached thumbnail was fetched again");

  const redact = { type: "m.room.redaction", event_id: "$r", room_id: "!room:local", sender: "@a:local", redacts: "$two", content: {} };
  writeFileSync(fixture, JSON.stringify([redact]));
  await colors(["--fixture", fixture]);
  if (readdirSync(cache).length !== 1) fail(null, "a redacted photo kept its cached thumbnail");

  const plain = await still(["--db", db, "--window-frame", "0", "--homeserver", "http://matrix.example", "--token", TOKEN]);
  if (plain.status === 0 || !plain.stderr.includes("over http")) fail(plain, "the token could leave over plain http");
  console.log("thumbs verification passed");
} finally {
  server.close();
  rmSync(dir, { recursive: true, force: true });
}
