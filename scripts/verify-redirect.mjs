import { spawn } from "node:child_process";
import net from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));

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

function serve(onRequest) {
  return new Promise((resolve) => {
    const requests = [];
    const server = net.createServer((socket) => {
      const chunks = [];
      socket.on("data", (chunk) => {
        chunks.push(chunk);
        const raw = Buffer.concat(chunks);
        if (!raw.includes(Buffer.from("\r\n\r\n"))) return;
        const request = raw.toString("utf8");
        requests.push(request);
        socket.end(onRequest(request));
      });
    });
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolve({ server, requests, port: address.port });
    });
  });
}

if (!leaked("GET /obj HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n")) {
  console.error("negative control accepted a forwarded bearer");
  process.exit(1);
}
console.log("negative control rejected");

const cdn = await serve(() => "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\ncdn-bytes");
const home = await serve(
  () =>
    `HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:${cdn.port}/obj\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret`,
);
const moved = await serve(
  () =>
    "HTTP/1.1 301 Moved Permanently\r\nLocation: http://cdn.example/file\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret",
);

try {
  const followed = await still([
    "--fetch",
    `http://127.0.0.1:${home.port}/_matrix/client/v1/media/download/example.org/ABC`,
    "--token",
    "secret-token",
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
    `http://127.0.0.1:${moved.port}/_matrix/client/v1/media/download/example.org/ABC`,
    "--token",
    "secret-token",
  ]);
  if (refused.status === 0 || refused.stdout.includes("secret") || !refused.stderr.includes("refusing media redirect")) {
    console.error(refused.stdout);
    console.error(refused.stderr);
    process.exit(1);
  }
  console.log("redirect verification passed");
} finally {
  cdn.server.close();
  home.server.close();
  moved.server.close();
}
