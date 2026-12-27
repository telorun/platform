// usage: node scripts/forward-relay.mjs <port> <upstream port>
//
// Accepts TLS connections at a port of loopback and carries each to another, which may be gone for a moment. One that
// is refused, or cut before a byte came back, is opened again for 10 seconds and sent what its client said so far: of
// TLS that is its greeting alone, so nothing is asked twice. Once a byte came back, a cut is the client's to see.
import { connect, createServer } from "node:net";

const [port, upstream] = process.argv.slice(2).map(Number);
const WITHIN = 10_000;
const AGAIN_AFTER = 100;

const server = createServer({ allowHalfOpen: true }, (client) => {
  const deadline = Date.now() + WITHIN;
  let said = [];
  let ended = false;
  let answered = false;
  let onward;

  const open = () => {
    const attempt = connect({ host: "127.0.0.1", port: upstream, allowHalfOpen: true });
    onward = attempt;
    for (const chunk of said) attempt.write(chunk);
    if (ended) attempt.end();
    attempt.on("data", (chunk) => {
      answered = true;
      said = [];
      if (!client.write(chunk)) attempt.pause();
    });
    attempt.on("drain", () => client.resume());
    attempt.on("end", () => {
      if (answered) client.end();
      else attempt.destroy();
    });
    // Every failure is followed by `close`, which decides.
    attempt.on("error", () => {});
    attempt.on("close", () => {
      if (!answered && !client.destroyed && Date.now() < deadline) setTimeout(() => client.destroyed || open(), AGAIN_AFTER);
      else if (!client.writableEnded) client.destroy();
    });
  };

  client.on("data", (chunk) => {
    if (!answered) said.push(chunk);
    if (!onward.destroyed && !onward.write(chunk)) client.pause();
  });
  client.on("drain", () => onward.resume());
  client.on("end", () => {
    ended = true;
    onward.end();
  });
  client.on("error", () => {});
  client.on("close", () => onward.destroy());
  open();
});
server.on("error", (error) => {
  console.error(`the relay at ${port} failed: ${error.message}`);
  process.exit(1);
});
server.listen(port, "127.0.0.1");
