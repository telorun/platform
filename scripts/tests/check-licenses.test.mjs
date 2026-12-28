// The license check over a tree of its own. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../check-licenses.mjs", import.meta.url));
const LICENSE = "# SUSTAINABLE USE LICENSE\n";

const made = [];
after(() => made.forEach((dir) => rmSync(dir, { recursive: true, force: true })));

describe("check-licenses", () => {
  it("requires the root's LICENSE in each directory of provisioners/", () => {
    const root = mkdtempSync(join(tmpdir(), "check-licenses-"));
    made.push(root);
    execFileSync("git", ["init", "-q"], { cwd: root });
    mkdirSync(join(root, "scripts"));
    mkdirSync(join(root, "provisioners", "acme"), { recursive: true });
    copyFileSync(SCRIPT, join(root, "scripts", "check-licenses.mjs"));
    writeFileSync(join(root, "LICENSE"), LICENSE);
    writeFileSync(join(root, "provisioners", "acme", "telo.yaml"), "kind: Telo.Application\n");
    const check = () => spawnSync(process.execPath, [join(root, "scripts", "check-licenses.mjs")], { encoding: "utf8" });

    const without = check();
    assert.equal(without.status, 1);
    assert.match(without.stderr, /^✗ provisioners\/acme\/ has no LICENSE of its own\.$/m);

    writeFileSync(join(root, "provisioners", "acme", "LICENSE"), LICENSE);
    assert.equal(check().status, 0);
  });
});
