import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const features = join(root, "client", "fixtures", "features.json");

function still(args) {
  return spawnSync(
    "cargo",
    ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
    { cwd: root, encoding: "utf8", env: { ...process.env, CARGO_TERM_COLOR: "never" } },
  );
}

function allowed(result) {
  return result.status === 0 && result.stdout.trim() === "send allowed" && !result.stderr.includes("send refused");
}

if (allowed({ status: 2, stdout: "", stderr: "send refused rejected\n" })) {
  console.error("negative control accepted a rejected voice note");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-bridge-"));
const db = join(dir, "timeline.db");
try {
  const image = still([
    "--fixture", features, "--db", db, "--send", "image", "--mime", "image/jpeg",
    "--bridge-check", "/usr/bin/true",
  ]);
  if (!allowed(image)) {
    console.error(image.stdout);
    console.error(image.stderr);
    process.exit(image.status || 1);
  }
  const voice = still([
    "--db", db, "--send", "voice", "--mime", "audio/ogg", "--bridge-check", "/usr/bin/true",
  ]);
  if (voice.status !== 2 || !voice.stderr.includes("send refused rejected") || voice.stdout.includes("send allowed")) {
    console.error(voice.stdout);
    console.error(voice.stderr);
    process.exit(1);
  }
  const down = still([
    "--db", db, "--send", "image", "--mime", "image/jpeg", "--bridge-check", "/usr/bin/false",
  ]);
  if (down.status !== 2 || !down.stderr.includes("send refused bridge-down")) {
    console.error(down.stdout);
    console.error(down.stderr);
    process.exit(1);
  }
  const gap = still(["--db", db, "--dump", "--terminal", "halfblocks", "--bridge-check", "/usr/bin/false"]);
  const quiet = still(["--db", db, "--dump", "--terminal", "halfblocks", "--bridge-check", "/usr/bin/true"]);
  if (gap.status !== 0 || !gap.stdout.includes("bridge\tGAP\tprocess=down") || !gap.stdout.includes("$photo\tPHOTO")) {
    console.error(gap.stdout);
    console.error(gap.stderr);
    process.exit(gap.status || 1);
  }
  if (quiet.status !== 0 || quiet.stdout.includes("bridge\tGAP")) {
    console.error(quiet.stdout);
    console.error(quiet.stderr);
    process.exit(1);
  }
  console.log("bridge verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
