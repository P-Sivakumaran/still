import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const sync = join(root, "client", "fixtures", "sync.json");
const expected = "/_matrix/client/v3/sync?since=s72595_4483_1934&timeout=30000";

function still(args) {
  return spawnSync(
    "cargo",
    ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
    { cwd: root, encoding: "utf8", env: { ...process.env, CARGO_TERM_COLOR: "never" } },
  );
}

function problems(path) {
  const errors = [];
  if (path !== expected) errors.push("timeout missing");
  if (path.includes("access_token")) errors.push("token in path");
  return errors;
}

if (problems("").length === 0) {
  console.error("negative control accepted an empty sync path");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-poll-"));
const db = join(dir, "timeline.db");
try {
  const printed = still(["--sync", sync, "--db", db, "--print-sync", "--timeout-ms", "30000"]);
  if (printed.status !== 0) {
    console.error(printed.stdout);
    console.error(printed.stderr);
    process.exit(printed.status || 1);
  }
  const found = problems(printed.stdout.trim());
  if (found.length) {
    console.error(found.join("\n"));
    console.error(printed.stdout);
    process.exit(1);
  }
  console.log("poll verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
