import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));

function problems(text) {
  const rows = text
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => line.split("\t"));
  const errors = [];
  const line = (id, kind) => rows.find((row) => row[0] === id && row[1] === kind);
  const has = (row, fragment) => row && row.join("\t").includes(fragment);
  const photo = line("$photo", "PHOTO");
  const voice = line("$voice", "VOICE");
  const gallery = line("$gal", "GALLERY");
  const photos = rows.filter((row) => row[1] === "PHOTO");
  const gifs = rows.filter((row) => row[1] === "GIF");

  if (!rows.some((row) => row[0] === "PROTOCOL" && row[1] === "kitty")) {
    errors.push("protocol is not kitty");
  }
  if (photos.length !== 3) errors.push(`photo count ${photos.length}`);
  if (!has(photo, "file=IMG_1.jpg") || !has(photo, "caption=sunset, later")) {
    errors.push("edited photo caption missing");
  }
  if (text.includes("sunset on the roof")) errors.push("old caption still visible");
  if (!line("$album2", "PHOTO") || !line("$album3", "PHOTO")) errors.push("album photos merged or dropped");
  if (rows.some((row) => row[1] === "GALLERY" && row.join("\t").includes("count=3"))) {
    errors.push("album was invented as a gallery");
  }
  const video = line("$video", "VIDEO");
  if (!has(video, "duration_ms=15000") || !has(video, "poster=yes")) errors.push("video is not a poster");
  if (!has(voice, "duration_ms=3200") || !has(voice, "waveform=stored") || !has(voice, "bars=no")) {
    errors.push("voice line incomplete");
  }
  if (!has(voice, "prefetch=no") || !has(voice, "open=refused")) errors.push("view-once can still open");
  if (!line("$song", "AUDIO")) errors.push("music file was treated as voice");
  const pdf = line("$pdf", "FILE");
  if (!has(pdf, "file=notes.pdf") || !has(pdf, "mime=application/pdf") || !has(pdf, "size=4096")) {
    errors.push("file line incomplete");
  }
  const sticker = line("$stk", "STICKER");
  if (!has(sticker, "bytes=encrypted") || !has(sticker, "label=cat")) errors.push("encrypted sticker dropped");
  if (gifs.length !== 2) errors.push(`gif count ${gifs.length}`);
  if (!has(gallery, "count=2") || !has(gallery, "first=a.jpg")) errors.push("gallery did not walk items");
  const place = line("$loc", "LOCATION");
  if (!has(place, "place=Cafe Rio") || !has(place, "geo=geo:-33.86,151.21")) errors.push("location dropped");
  const link = line("$link", "LINK");
  if (!has(link, "title=Example") || !has(link, "site=Example Site") || !has(link, "description=A page")) {
    errors.push("link preview missing");
  }
  if (text.includes("Should Not Show")) errors.push("preview url outside the body was shown");
  const reply = line("$reply", "TEXT");
  if (!has(reply, "body=nice photo") || !has(reply, "reply_to=$photo")) errors.push("reply edit lost its target");
  const react = line("$photo", "REACT");
  if (!has(react, "key=+1") || !has(react, "count=1")) errors.push("duplicate reaction counted twice");
  if (text.includes("secret plan")) errors.push("redacted notice still visible");
  if (!has(line("$poll", "POLL"), "question=Tea or coffee?")) errors.push("poll question missing");
  if (!has(line("$vanish", "TEXT"), "timer=after_send")) errors.push("disappearing timer missing");
  if (!has(line("$hello", "TEXT"), "body=hello")) errors.push("plain text missing");
  return errors;
}

const negative = problems("PROTOCOL\thalfblocks\n");
if (negative.length === 0) {
  console.error("negative control accepted a transcript with no shared media");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-"));
const db = join(dir, "timeline.db");
const fixture = join(root, "client", "fixtures", "room.json");
const base = [
  "run",
  "--manifest-path",
  join(root, "client", "Cargo.toml"),
  "--color",
  "never",
  "--",
  "--db",
  db,
  "--dump",
  "--terminal",
  "ghostty",
];

function dump(extra) {
  const result = spawnSync("cargo", [...base, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TERM_COLOR: "never" },
  });
  if (result.status !== 0) {
    console.error(result.stdout);
    console.error(result.stderr);
    process.exit(result.status ?? 1);
  }
  return result.stdout;
}

try {
  const first = dump(["--fixture", fixture]);
  const firstProblems = problems(first);
  if (firstProblems.length) {
    console.error(first);
    console.error(firstProblems.join("\n"));
    process.exit(1);
  }
  const second = dump([]);
  if (second !== first) {
    console.error("second read of the database changed the transcript");
    process.exit(1);
  }
  console.log("transcript verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
