import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer as createHttps, request } from "node:https";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

const directory = mkdtempSync(join(tmpdir(), "forward-relay-"));
execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
  "-keyout", join(directory, "key.pem"), "-out", join(directory, "cert.pem")], { stdio: "ignore" });
const [key, cert] = ["key.pem", "cert.pem"].map((file) => readFileSync(join(directory, file)));
after(() => rmSync(directory, { recursive: true }));

async function freePort() {
  const server = createServer().listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  server.close();
  await once(server, "close");
  return port;
}

async function relayed(t) {
  const [port, upstream] = [await freePort(), await freePort()];
  const relay = spawn(process.execPath, [fileURLToPath(new URL("../forward-relay.mjs", import.meta.url)), String(port), String(upstream)], { stdio: "inherit" });
  t.after(() => relay.kill());
  for (;;) {
    const probe = connect(port, "127.0.0.1");
    const open = await once(probe, "connect").then(() => true, () => false);
    probe.destroy();
    if (open) return { port, upstream };
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

function ask(port, body = "") {
  return new Promise((resolve, reject) => {
    const sent = request({ host: "127.0.0.1", port, method: "POST", ca: cert, agent: false }, async (answer) => {
      let text = "";
      try {
        for await (const chunk of answer) text += chunk;
        resolve(text);
      } catch (error) {
        reject(error);
      }
    });
    sent.on("error", reject);
    sent.end(body);
  });
}

/** A TLS server that answers a request with its body, and how many requests it was asked. */
async function serve(t, port, answer) {
  const asked = [];
  const server = createHttps({ key, cert }, async (incoming, outgoing) => {
    let body = "";
    for await (const chunk of incoming) body += chunk;
    asked.push(body.length);
    answer(outgoing, body);
  });
  t.after(() => { server.closeAllConnections(); server.close(); });
  server.listen(port, "127.0.0.1");
  await once(server, "listening");
  return asked;
}

test("a connection opened while nothing listens is answered once something does", async (t) => {
  const { port, upstream } = await relayed(t);
  const answer = ask(port, "hello");
  await new Promise((resolve) => setTimeout(resolve, 500));
  const asked = await serve(t, upstream, (outgoing, body) => outgoing.end(body));
  assert.equal(await answer, "hello");
  assert.deepEqual(asked, [5]);
});

test("a connection cut before a byte came back is opened again, and a large body passes whole", async (t) => {
  const { port, upstream } = await relayed(t);
  const cutting = createServer((socket) => socket.once("data", () => { socket.destroy(); cutting.close(); }));
  cutting.listen(upstream, "127.0.0.1");
  await once(cutting, "listening");
  const body = "x".repeat(8 << 20);
  const answer = ask(port, body);
  await once(cutting, "close");
  const asked = await serve(t, upstream, (outgoing, text) => outgoing.end(text));
  assert.equal((await answer).length, body.length);
  assert.deepEqual(asked, [body.length]);
});

test("a request that was sent is never sent again: its cut is the client's to see", async (t) => {
  const { port, upstream } = await relayed(t);
  const asked = await serve(t, upstream, (outgoing) => outgoing.socket.destroy());
  await assert.rejects(ask(port, "once"));
  assert.deepEqual(asked, [4]);
});
