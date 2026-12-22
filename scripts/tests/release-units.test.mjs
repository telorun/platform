// The units a release commit released, read from its ledger. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { imageTags } from "../image-tags.mjs";
import { movesForward } from "../release-forward.mjs";
import { unitTags } from "../release-tag.mjs";
import { movedUnits, movedVersions, publishedName } from "../release-units.mjs";

const made = [];
after(() => made.forEach((dir) => rmSync(dir, { recursive: true, force: true })));

function git(cwd, ...args) {
  return execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
}

function commitLedger(root, units) {
  mkdirSync(join(root, ".changes"), { recursive: true });
  writeFileSync(join(root, ".changes", "ledger.yaml"), `units:\n${Object.entries(units).map(([key, version]) => `  ${key}:\n    version: ${version}\n`).join("")}`);
  git(root, "add", ".");
  git(root, "commit", "-q", "-m", "x");
  return git(root, "rev-parse", "HEAD");
}

describe("movedVersions", () => {
  it("names the units whose recorded version the commit moved, and no other", () => {
    const root = mkdtempSync(join(tmpdir(), "release-units-"));
    made.push(root);
    git(root, "init", "-q", "-b", "main");
    git(root, "config", "user.email", "t@example.com");
    git(root, "config", "user.name", "T");
    git(root, "config", "commit.gpgsign", "false");
    commitLedger(root, { "apps/studio": "0.49.0", "apps/agent": "0.7.0" });
    const release = commitLedger(root, { "apps/studio": "0.50.0", "apps/agent": "0.7.0", "apps/new": "0.1.0" });
    assert.deepEqual(movedVersions({ cwd: root, commit: release }), [
      { key: "apps/new", version: "0.1.0" },
      { key: "apps/studio", version: "0.50.0" },
    ]);
  });
});

describe("movedUnits", () => {
  const order = [
    { key: "apps/studio", ecosystem: "docker", destination: "ghcr.io/telorun/studio-web", tag: "apps/studio@0.50.0", path: "apps/studio" },
    { key: "apps/control-plane", ecosystem: "cargo", tag: "apps/control-plane@0.8.0", path: "apps/control-plane" },
    { key: "apps/agent", ecosystem: "docker", destination: "docker.io/telorun/telo-agent", tag: "apps/agent@0.8.0", path: "apps/agent" },
  ];

  it("gives each moved unit a row per package, named as its registry names it", () => {
    const rows = movedUnits({
      moved: [{ key: "apps/studio", version: "0.50.0" }, { key: "apps/control-plane", version: "0.8.0" }],
      order,
      read: () => '[package]\nname = "telo-control-plane"\nversion = "0.8.0"\n',
    });
    assert.deepEqual(rows.map((row) => [row.key, row.ecosystem, row.name, row.version]), [
      ["apps/studio", "docker", "ghcr.io/telorun/studio-web", "0.50.0"],
      ["apps/control-plane", "cargo", "telo-control-plane", "0.8.0"],
    ]);
    assert.equal(publishedName({ ecosystem: "cargo", path: "x" }, () => "[package]\nname = \"y\"\n"), "y");
  });
});

describe("image tags", () => {
  const units = [{ key: "apps/agent", ecosystem: "docker", name: "docker.io/telorun/telo-agent", version: "0.8.0" }];

  it("tags the version and the commit, and `latest` while no tag of the unit is higher", () => {
    assert.deepEqual(imageTags({ units, key: "apps/agent", sha: "abc1234", unitTags: ["apps/agent@0.7.0", "apps/agent@0.8.0"] }).tags, [
      "docker.io/telorun/telo-agent:latest",
      "docker.io/telorun/telo-agent:0.8.0",
      "docker.io/telorun/telo-agent:sha-abc1234",
    ]);
    assert.ok(!imageTags({ units, key: "apps/agent", sha: "abc1234", unitTags: ["apps/agent@0.9.0"] }).tags.some((tag) => tag.endsWith(":latest")));
  });

  it("gives a unit the release did not move no tag", () => {
    assert.deepEqual(imageTags({ units, key: "apps/studio", sha: "abc1234", unitTags: [] }), { version: "", tags: [] });
  });

  it("moves forward only, comparing numbers and not text", () => {
    assert.ok(movesForward({ unit: "apps/studio", version: "0.10.0", tags: ["apps/studio@0.9.0", "apps/agent@9.0.0"] }));
    assert.ok(!movesForward({ unit: "apps/studio", version: "0.9.0", tags: ["apps/studio@0.10.0"] }));
  });
});

describe("unitTags", () => {
  it("names each unit once, whatever the number of packages it ships", () => {
    const rows = [
      { key: "apps/agent", tag: "apps/agent@0.8.0" },
      { key: "apps/agent", tag: "apps/agent@0.8.0" },
      { key: "apps/studio", tag: "apps/studio@0.50.0" },
      { key: "no-tag" },
    ];
    assert.deepEqual(unitTags(rows), ["apps/agent@0.8.0", "apps/studio@0.50.0"]);
  });
});
