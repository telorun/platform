// `apps/studio/install/studio.sh` against a release server and a home of its own, with stand-ins for `uname`, `ldd`
// and macOS's own programs: the machines it refuses, what it verifies, where it installs, and when it downloads.
// It runs on Linux: elsewhere the script would read that machine's own applications.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { ROOT } from "../repository-root.mjs";
import { installScript } from "../studio-release.mjs";

const cleanups = [];
after(() => cleanups.reverse().forEach((clean) => clean()));

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** A release's files over HTTP: `{ url, asked }`. `listed` replaces the bytes `checksums.txt` is made of. */
async function serve(asset, bytes, listed = bytes) {
  const files = { [`/${asset}`]: bytes, "/checksums.txt": `${sha256(listed)}  ${asset}\n` };
  const asked = [];
  const server = createServer((request, response) => {
    asked.push(request.url);
    response.writeHead(request.url in files ? 200 : 404).end(files[request.url]);
  });
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
  cleanups.push(() => server.close());
  return { url: `http://127.0.0.1:${server.address().port}`, asked };
}

/** An AppImage whose unpacked `AppRun` runs a program of its own directory (`sleep`, by its name: coreutils may be one program) until the test ends, or ends with `exit`. */
const appImage = (exit) => `#!/bin/sh
[ "$1" = --appimage-extract ] || exit 9
mkdir -p squashfs-root
cp "$(command -v sleep)" squashfs-root/sleep
cat >squashfs-root/AppRun <<'RUN'
#!/bin/sh
echo "said by Studio"
${exit === undefined ? 'echo $$ >>"$HOME/pids"\nexec "$(dirname "$0")/sleep" 60' : `exit ${exit}`}
RUN
chmod +x squashfs-root/AppRun
`;

/** What stands in for macOS: a disk image is its version, an app keeps its own in `Contents/Info`. */
const MACOS = {
  hdiutil: `if [ "$1" = attach ]; then
  for last; do :; done
  while [ "$1" != -mountpoint ]; do shift; done
  mkdir -p "$2/telo-studio.app/Contents"; cp "$last" "$2/telo-studio.app/Contents/Info"
else
  for last; do :; done
  rm -rf "$last/telo-studio.app"
fi`,
  defaults: 'cat "$2"',
  open: 'echo "$1" >>"$HOME/opened"',
  ps: "echo /sbin/launchd",
};

function machine({ system = "Linux", processor = "x86_64", ldd = "ldd (GNU libc) 2.39", programs = {} } = {}) {
  const directory = mkdtempSync(join(tmpdir(), "studio-install-"));
  cleanups.push(() => rmSync(directory, { recursive: true, force: true }));
  const [tools, home] = [join(directory, "tools"), join(directory, "home")];
  mkdirSync(tools);
  mkdirSync(home);
  cleanups.push(() => {
    for (const pid of pids()) process.kill(Number(pid));
  });
  const pids = () => (existsSync(join(home, "pids")) ? readFileSync(join(home, "pids"), "utf8").trim().split("\n") : []);
  const all = { uname: `if [ "$1" = -s ]; then echo ${system}; else echo ${processor}; fi`, ldd: `echo '${ldd}'`, ...programs };
  for (const [name, body] of Object.entries(all)) writeFileSync(join(tools, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });

  const run = async (version, url, { args = [], env = {} } = {}) => {
    const script = join(directory, `studio-${version}.sh`);
    writeFileSync(script, installScript("studio.sh", version).replace(/^RELEASE_URL=.*$/m, `RELEASE_URL='${url}'`));
    const child = spawn("sh", [script, ...args], {
      env: { PATH: `${tools}:${process.env.PATH}`, HOME: home, DISPLAY: ":0", ...env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    const said = { out: "", error: "" };
    child.stdout.on("data", (chunk) => (said.out += chunk));
    child.stderr.on("data", (chunk) => (said.error += chunk));
    const code = await new Promise((ended) => child.on("close", ended));
    return { code, ...said };
  };
  return { home, run, pids };
}

const NOWHERE = "http://127.0.0.1:9";
const OPEN = "Telo Studio is open. Next time, open it from your applications.\n";

describe("studio.sh", { skip: process.platform !== "linux", concurrency: true }, () => {
  it("refuses a machine with no desktop build, naming the Studio server, and writes nothing", async () => {
    for (const [given, key] of [
      [{ processor: "aarch64" }, "linux-arm64"],
      [{ ldd: "musl libc (x86_64)" }, "linux-amd64-musl"],
      [{ system: "FreeBSD", processor: "amd64" }, "freebsd-amd64"],
    ]) {
      const { home, run } = machine(given);
      const { code, out, error } = await run("1.2.0", NOWHERE);
      assert.equal(code, 1);
      assert.equal(out, "");
      assert.equal(
        error,
        `studio.sh: no Telo Studio for ${key}. Builds exist for macOS on arm64 and amd64, Linux (glibc) on amd64 and Windows on amd64. To use Studio in a browser instead, run the Studio server: curl -fsSL https://telo.sh/studio-server.sh | sh\n`,
      );
      assert.deepEqual(readdirSync(home), []);
    }
  });

  it("refuses arguments, a Linux with no graphical session and a template", async () => {
    const { home, run } = machine();
    const given = await run("1.2.0", NOWHERE, { args: ["--port", "7601"] });
    assert.equal(given.code, 1);
    assert.match(given.error, /'--port' was given.*studio-server\.sh \| sh -s -- --port 7601\n$/);
    const headless = await run("1.2.0", NOWHERE, { env: { DISPLAY: "" } });
    assert.equal(headless.code, 1);
    assert.match(headless.error, /no graphical session is here.*nothing was installed.*studio-server\.sh/);
    assert.deepEqual(readdirSync(home), []);

    const template = spawn("sh", [join(ROOT, "apps/studio/install/studio.sh")], { stdio: ["ignore", "ignore", "pipe"] });
    let error = "";
    template.stderr.on("data", (chunk) => (error += chunk));
    assert.equal(await new Promise((ended) => template.on("close", ended)), 1);
    assert.equal(error, "studio.sh: this copy is a template; run the one at https://telo.sh/studio.sh\n");
  });

  it("installs nothing when the download does not match checksums.txt", async () => {
    const { home, run } = machine();
    const release = await serve("telo-studio_1.2.0_amd64.AppImage", appImage(), "some other bytes");
    const { code, error } = await run("1.2.0", release.url);
    assert.equal(code, 1);
    assert.match(error, /telo-studio_1\.2\.0_amd64\.AppImage does not match checksums\.txt; nothing was installed\.\n$/);
    assert.deepEqual(readdirSync(join(home, ".local/share")), []);
  });

  it("installs on Linux with a menu entry, opens Studio, and downloads again only for a newer release", async () => {
    const { home, run, pids } = machine();
    const share = join(home, ".local/share");
    const installed = join(share, "telo-studio");
    const release = await serve("telo-studio_1.2.0_amd64.AppImage", appImage());
    const first = await run("1.2.0", release.url);
    assert.equal(first.error, "");
    assert.equal(first.out, `Downloading Telo Studio 1.2.0 (linux-amd64)… verified against checksums.txt\nInstalled in ${installed}\n${OPEN}`);
    assert.deepEqual(readdirSync(share).sort(), ["applications", "telo-studio"]);
    const entry = readFileSync(join(share, "applications/telo-studio.desktop"), "utf8");
    assert.match(entry, new RegExp(`^Exec="${installed}/AppRun"$`, "m"));
    assert.match(entry, new RegExp(`^Icon=${installed}/telo-studio.png$`, "m"));
    assert.equal(pids().length, 1);

    const again = await run("1.1.9", NOWHERE);
    assert.deepEqual(again, { code: 0, out: OPEN, error: "" });

    // It runs, so its files are not replaced under it.
    const newer = await serve("telo-studio_1.10.0_amd64.AppImage", appImage());
    const refused = await run("1.10.0", newer.url);
    assert.equal(refused.code, 1);
    assert.equal(refused.error, "studio.sh: Telo Studio 1.2.0 is running; quit it and run this again to install 1.10.0. Nothing was installed.\n");
    assert.deepEqual(newer.asked, []);

    for (const pid of pids()) process.kill(Number(pid));
    rmSync(join(home, "pids"));
    const updated = await run("1.10.0", newer.url);
    assert.equal(updated.error, "");
    assert.equal(readFileSync(join(installed, "version"), "utf8"), "1.10.0\n");
    assert.deepEqual(readdirSync(share).sort(), ["applications", "telo-studio"]);
  });

  it("says where the output is when Studio does not start", async () => {
    const { home, run } = machine();
    const release = await serve("telo-studio_1.2.0_amd64.AppImage", appImage(3));
    const { code, error } = await run("1.2.0", release.url);
    const log = join(home, ".local/share/telo-studio/output.log");
    assert.equal(code, 1);
    assert.equal(error, `studio.sh: Telo Studio did not start: said by Studio. Its output is in ${log}\n`);
    assert.equal(readFileSync(log, "utf8"), "said by Studio\n");
  });

  it("installs the app of the machine's disk image on macOS and opens it", async () => {
    for (const [processor, asset] of [["arm64", "telo-studio_1.2.0_aarch64.dmg"], ["x86_64", "telo-studio_1.2.0_x64.dmg"]]) {
      const { home, run } = machine({ system: "Darwin", processor, programs: MACOS });
      const release = await serve(asset, "1.2.0\n");
      const first = await run("1.2.0", release.url);
      assert.equal(first.error, "");
      const app = join(home, "Applications/telo-studio.app");
      assert.equal(readFileSync(join(app, "Contents/Info"), "utf8"), "1.2.0\n");
      assert.deepEqual(readdirSync(join(home, "Applications")), ["telo-studio.app"]);
      assert.deepEqual(await run("1.2.0", NOWHERE), { code: 0, out: OPEN, error: "" });
      assert.equal(readFileSync(join(home, "opened"), "utf8"), `${app}\n${app}\n`);
    }
  });
});
