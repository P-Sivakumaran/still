import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const sync = join(root, "client", "fixtures", "sync.json");

function still(args) {
  return spawnSync(
    "cargo",
    ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--", ...args],
    { cwd: root, encoding: "utf8", env: { ...process.env, CARGO_TERM_COLOR: "never" } },
  );
}

function fail(result, message) {
  console.error(message);
  console.error(result.stdout);
  console.error(result.stderr);
  process.exit(result.status || 1);
}

function problems(text) {
  const errors = [];
  if (!text.includes("$syncphoto\tPHOTO")) errors.push("sync photo missing");
  if (!text.includes("mxc=mxc://example.org/FHyPlCeYUSFFxlgbQYZmoEoe")) errors.push("mxc missing");
  return errors;
}

if (problems("").length === 0) {
  console.error("negative control accepted an empty transcript");
  process.exit(1);
}
console.log("negative control rejected");

const dir = mkdtempSync(join(tmpdir(), "still-sync-"));
const db = join(dir, "timeline.db");
try {
  const dumped = still(["--sync", sync, "--db", db, "--dump", "--terminal", "halfblocks"]);
  if (dumped.status !== 0) fail(dumped, "sync import failed");
  const dumpedProblems = problems(dumped.stdout);
  if (dumpedProblems.length) fail(dumped, dumpedProblems.join("\n"));
  const since = still(["--db", db, "--print-since"]);
  if (since.status !== 0 || since.stdout.trim() !== "s72595_4483_1934") {
    fail(since, "next_batch was not stored");
  }
  const again = still(["--sync", sync, "--db", db, "--print-since"]);
  if (again.status !== 0 || again.stdout.trim() !== "s72595_4483_1934") {
    fail(again, "second sync changed the token");
  }
  console.log("sync verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
