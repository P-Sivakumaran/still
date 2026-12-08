import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const sync = join(root, "client", "fixtures", "sync.json");
const expectedSync = "/_matrix/client/v3/sync?since=s72595_4483_1934";
const expectedThumb =
  "/_matrix/client/v1/media/thumbnail/example.org/FHyPlCeYUSFFxlgbQYZmoEoe?width=320&height=240&method=scale";

function still(args) {
  return spawnSync(
    "cargo",
    ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
    { cwd: root, encoding: "utf8", env: { ...process.env, CARGO_TERM_COLOR: "never" } },
  );
}

function problems(syncPath, thumbPath) {
  const errors = [];
  if (syncPath !== expectedSync) errors.push("since missing");
  if (thumbPath !== expectedThumb) errors.push("thumbnail query missing");
  if (syncPath.includes("access_token") || thumbPath.includes("access_token")) errors.push("token in path");
  if (thumbPath.includes("animated")) errors.push("thumbnail asks for animation");
  return errors;
}

if (problems("", "").length === 0) {
  console.error("negative control accepted an empty sync path");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-next-"));
const db = join(dir, "timeline.db");
try {
  const printed = still(["--sync", sync, "--db", db, "--print-sync"]);
  const thumb = still(["--verify-thumb", "mxc://example.org/FHyPlCeYUSFFxlgbQYZmoEoe"]);
  if (printed.status !== 0 || thumb.status !== 0) {
    console.error(printed.stdout);
    console.error(printed.stderr);
    console.error(thumb.stdout);
    console.error(thumb.stderr);
    process.exit(printed.status || thumb.status || 1);
  }
  const found = problems(printed.stdout.trim(), thumb.stdout.trim());
  if (found.length) {
    console.error(found.join("\n"));
    console.error(printed.stdout);
    console.error(thumb.stdout);
    process.exit(1);
  }
  console.log("next sync verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
