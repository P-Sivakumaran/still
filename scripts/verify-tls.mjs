import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import https from "node:https";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dir = mkdtempSync(join(tmpdir(), "still-tls-"));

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

function leaked(request) {
  return /authorization\s*:/i.test(request) || request.includes("access_token");
}

function openssl(args) {
  const result = spawnSync("openssl", args, { cwd: dir, encoding: "utf8" });
  if (result.status !== 0) {
    console.error(result.stdout);
    console.error(result.stderr);
    process.exit(result.status || 1);
  }
}

function serve(options, onRequest) {
  return new Promise((resolve) => {
    const requests = [];
    const server = https.createServer(options, (req, res) => {
      const lines = [`${req.method} ${req.url} HTTP/1.1`];
      for (const [key, value] of Object.entries(req.headers)) lines.push(`${key}: ${value}`);
      const request = lines.join("\r\n");
      requests.push(request);
      const response = onRequest(request);
      res.writeHead(response.status, response.headers);
      res.end(response.body);
    });
    server.listen(0, "127.0.0.1", () => {
      resolve({ server, requests, port: server.address().port });
    });
  });
}

if (!leaked("GET /obj HTTP/1.1\r\nauthorization: Bearer secret")) {
  console.error("negative control accepted a forwarded bearer");
  process.exit(1);
}
console.log("negative control rejected");

openssl([
  "req", "-x509", "-newkey", "rsa:2048", "-sha256", "-days", "2", "-nodes",
  "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=still-test-ca",
  "-addext", "basicConstraints=critical,CA:TRUE",
  "-addext", "keyUsage=critical,keyCertSign,cRLSign",
]);
openssl([
  "req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem",
  "-subj", "/CN=127.0.0.1", "-out", "server.csr",
]);
writeFileSync(
  join(dir, "server.ext"),
  "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
);
openssl([
  "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
  "-CAcreateserial", "-out", "cert.pem", "-days", "2", "-sha256", "-extfile", "server.ext",
]);

const tls = {
  key: readFileSync(join(dir, "key.pem")),
  cert: readFileSync(join(dir, "cert.pem")),
};
const ca = join(dir, "ca.pem");
const cdn = await serve(tls, () => ({
  status: 200,
  headers: { "Content-Length": "9", Connection: "close" },
  body: "cdn-bytes",
}));
const home = await serve(tls, () => ({
  status: 307,
  headers: {
    Location: `https://127.0.0.1:${cdn.port}/obj`,
    "Content-Length": "6",
    Connection: "close",
  },
  body: "secret",
}));
const untrusted = await serve(tls, () => ({
  status: 200,
  headers: { "Content-Length": "16", Connection: "close" },
  body: "untrusted-secret",
}));

try {
  const followed = await still([
    "--fetch",
    `https://127.0.0.1:${home.port}/_matrix/client/v1/media/download/example.org/ABC`,
    "--token",
    "secret-token",
    "--tls-root",
    ca,
  ]);
  if (followed.status !== 0 || followed.stdout !== "cdn-bytes") {
    console.error(followed.stdout);
    console.error(followed.stderr);
    process.exit(followed.status || 1);
  }
  if (home.requests.length !== 1 || !leaked(home.requests[0])) {
    console.error("homeserver request did not carry the bearer");
    console.error(home.requests[0] || "");
    process.exit(1);
  }
  if (cdn.requests.length !== 1 || leaked(cdn.requests[0])) {
    console.error("cdn request carried the bearer");
    console.error(cdn.requests[0] || "");
    process.exit(1);
  }
  const refused = await still([
    "--fetch",
    `https://127.0.0.1:${untrusted.port}/file`,
    "--token",
    "secret-token",
  ]);
  if (refused.status === 0 || refused.stdout.includes("untrusted-secret")) {
    console.error(refused.stdout);
    console.error(refused.stderr);
    process.exit(1);
  }
  console.log("tls verification passed");
} finally {
  cdn.server.close();
  home.server.close();
  untrusted.server.close();
  rmSync(dir, { recursive: true, force: true });
}
