// Which manifests the import upgrade hands the CLI. Run: node --test scripts/tests/*.test.mjs

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../upgrade-imports.mjs", import.meta.url));

const made = [];
after(() => made.forEach((dir) => rmSync(dir, { recursive: true, force: true })));

describe("upgrade-imports", () => {
  it("walks apps/ and provisioners/ when no directory is named", () => {
    const root = mkdtempSync(join(tmpdir(), "upgrade-imports-"));
    made.push(root);
    mkdirSync(join(root, "scripts"));
    copyFileSync(SCRIPT, join(root, "scripts", "upgrade-imports.mjs"));
    for (const dir of ["apps/a", "provisioners/b", "packages/c"]) {
      mkdirSync(join(root, dir), { recursive: true });
      writeFileSync(join(root, dir, "telo.yaml"), "imports:\n  Http: oci://example.test/http@1.0.0\n");
    }
    // The CLI the script is told to run prints the arguments it is given.
    const cli = join(root, "cli.mjs");
    writeFileSync(cli, "console.log(JSON.stringify(process.argv.slice(2)));\n");

    const out = execFileSync(process.execPath, [join(root, "scripts", "upgrade-imports.mjs")], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      env: { ...process.env, TELO_CLI: `${process.execPath} ${cli}` },
    });
    assert.deepEqual(JSON.parse(out), ["upgrade", "--recursive", "apps/a/telo.yaml", "provisioners/b/telo.yaml"]);
  });
});
