// The allow-lists of a release page. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { assetProblems, filesOf } from "../release-assets.mjs";

const made = [];
after(() => made.forEach((dir) => rmSync(dir, { recursive: true, force: true })));

const V = "0.50.0";
const INSTALLERS = [
  `telo-studio_${V}_aarch64.dmg`,
  `telo-studio_${V}_x64.dmg`,
  `telo-studio_${V}_x64_en-US.msi`,
  `telo-studio_${V}_x64-setup.exe`,
  `telo-studio_${V}_amd64.AppImage`,
  `telo-studio_${V}_amd64.deb`,
];
const STUDIO = [...INSTALLERS, "studio-web.tar.gz", "studio.sh", "studio.ps1", "checksums.txt"];

function directory(names) {
  const dir = mkdtempSync(join(tmpdir(), "release-assets-"));
  made.push(dir);
  for (const name of names) writeFileSync(join(dir, name), "x");
  return dir;
}

describe("Studio's release page", () => {
  it("accepts the six installers, the web build, the install scripts and the checksums, and nothing else", () => {
    assert.deepEqual(assetProblems({ unit: "apps/studio", version: V, names: filesOf(directory(STUDIO)) }), []);
  });

  it("fails on the files that reached v0.49.0's page: scripts and the studio server's executables", () => {
    const stray = ["index-4f2a.js", "telo-studio-server-0.5.0-linux-amd64-gnu", "caddy", "telo"];
    const problems = assetProblems({ unit: "apps/studio", version: V, names: filesOf(directory([...STUDIO, ...stray])) });
    assert.equal(problems.length, 1);
    for (const name of stray) assert.match(problems[0], new RegExp(name));
  });

  it("fails on a directory beside the files", () => {
    const dir = directory(STUDIO);
    mkdirSync(join(dir, "studio-web"));
    assert.match(assetProblems({ unit: "apps/studio", version: V, names: filesOf(dir) })[0], /studio-web\//);
  });

  it("fails on a missing installer, an installer of another version and a double", () => {
    assert.deepEqual(assetProblems({ unit: "apps/studio", version: V, names: STUDIO.filter((name) => !name.endsWith(".deb")) }), ["Linux .deb is missing"]);
    const other = STUDIO.map((name) => name.replace(V, "0.49.0"));
    assert.ok(assetProblems({ unit: "apps/studio", version: V, names: other }).some((problem) => problem.startsWith("not an asset of apps/studio@0.50.0")));
    assert.match(assetProblems({ unit: "apps/studio", version: V, names: [...STUDIO, `telo-studio_${V}_x64_de-DE.msi`] })[0], /Windows \.msi is filled 2 times/);
  });

  it("lets the installers arrive before the web build when the caller allows a missing one", () => {
    assert.deepEqual(assetProblems({ unit: "apps/studio", version: V, names: INSTALLERS, allowMissing: true }), []);
    assert.deepEqual(assetProblems({ unit: "apps/studio", version: V, names: INSTALLERS }), ["studio-web.tar.gz", "studio.sh", "studio.ps1", "checksums.txt"].map((name) => `${name} is missing`));
  });
});

describe("the other releases' pages", () => {
  it("holds the Studio server's release to its eight executables, two installers and checksums", () => {
    const names = [];
    for (const os of ["darwin", "windows"]) for (const arch of ["amd64", "arm64"]) names.push(`telo-studio-server-1.0.0-${os}-${arch}${os === "windows" ? ".exe" : ""}`);
    for (const arch of ["amd64", "arm64"]) for (const libc of ["gnu", "musl"]) names.push(`telo-studio-server-1.0.0-linux-${arch}-${libc}`);
    names.push("studio-server.sh", "studio-server.ps1", "checksums.txt");
    assert.deepEqual(assetProblems({ unit: "apps/studio-server", version: "1.0.0", names }), []);
    assert.match(assetProblems({ unit: "apps/studio-server", version: "1.0.0", names: [...names, "main.js"] })[0], /main\.js/);
  });

  it("holds the control plane's release to its files, the agent's programs and its bundles", () => {
    const archives = () => [{ files: [{ name: "caddy_2.0_linux_amd64.tar.gz" }, { name: "lego_v1_linux_amd64.tar.gz" }] }];
    const names = [
      "control-plane.sh", "compose.yaml", "telo-control-plane", "docker.sh", "install.sh", "THIRD_PARTY_NOTICES",
      "release.dsse.json", "release-keys.dsse.json", "checksums.txt",
      "telo-agent-2.0.0-linux-amd64", "telo-agent-2.0.0-linux-arm64",
      "telo-control-plane-2.0.0-linux-amd64.tar", "telo-control-plane-2.0.0-linux-arm64.tar",
      "caddy_2.0_linux_amd64.tar.gz", "lego_v1_linux_amd64.tar.gz",
    ];
    assert.deepEqual(assetProblems({ unit: "apps/control-plane", version: "2.0.0", names, archives }), []);
    assert.deepEqual(assetProblems({ unit: "apps/control-plane", version: "2.0.0", names: names.filter((name) => name !== "install.sh"), archives }), ["install.sh is missing"]);
    assert.match(assetProblems({ unit: "apps/control-plane", version: "2.0.0", names: [...names, "telo"], archives })[0], /telo\b/);
  });

  it("refuses a unit with no release page", () => {
    assert.throws(() => assetProblems({ unit: "apps/agent", version: "1.0.0", names: [] }), /has no GitHub release/);
  });
});
