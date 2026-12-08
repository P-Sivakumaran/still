import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const binaryArgs = ["run", "--manifest-path", join(root, "client", "Cargo.toml"), "--quiet", "--color", "never", "--"];

function still(args) {
  return spawnSync("cargo", [...binaryArgs, ...args], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TERM_COLOR: "never" },
  });
}

const bytes = Buffer.from("still-ciphertext");
const hash = createHash("sha256").update(bytes).digest("base64").replace(/=+$/, "");
const dir = mkdtempSync(join(tmpdir(), "still-media-"));
const file = join(dir, "cipher.bin");
writeFileSync(file, bytes);

try {
  const wrong = hash.endsWith("A") ? `${hash.slice(0, -1)}B` : `${hash}A`;
  const refused = still(["--verify-hash", file, wrong]);
  if (refused.status === 0) {
    console.error("negative control accepted a mismatched ciphertext hash");
    process.exit(1);
  }
  if (refused.status !== 2) {
    console.error(refused.stdout);
    console.error(refused.stderr);
    console.error(`mismatched hash exited ${refused.status}, expected 2`);
    process.exit(1);
  }
  console.log("negative control rejected");

  const matched = still(["--verify-hash", file, hash]);
  if (matched.status !== 0 || !matched.stdout.includes("hash matches")) {
    console.error(matched.stdout);
    console.error(matched.stderr);
    process.exit(matched.status || 1);
  }

  const path = still(["--verify-mxc", "mxc://example.org/FHyPlCeYUSFFxlgbQYZmoEoe"]);
  const printed = path.stdout.trim();
  if (path.status !== 0 || printed !== "/_matrix/client/v1/media/download/example.org/FHyPlCeYUSFFxlgbQYZmoEoe") {
    console.error(path.stdout);
    console.error(path.stderr);
    process.exit(1);
  }
  if (printed.includes("access_token")) {
    console.error("download path contains an access token");
    process.exit(1);
  }
  console.log("media verification passed");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
