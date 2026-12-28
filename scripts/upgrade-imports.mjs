#!/usr/bin/env node
// Bumps every pinned third-party import in this repository's manifests to the latest
// published version.
//
// `telo upgrade` already does the work for one manifest; what's missing is knowing WHICH files to
// hand it. So `apps/` and `provisioners/` are walked and selected on content — a file with a top-level `imports:` block
// is a module doc by definition, since a partial file may not carry one.
//
// Every discovered path goes to ONE `telo upgrade --recursive` invocation, not one per file: the
// command shares a single visited set across its arguments, so a library reached both directly and
// as a sibling import is upgraded once, and recursion is cycle-safe.
//
// The CLI is the pinned telo's, from `telo/`.
//
// Usage:
//   node scripts/upgrade-imports.mjs                       # everything under apps/ and provisioners/
//   node scripts/upgrade-imports.mjs --dry-run             # show what would change
//   node scripts/upgrade-imports.mjs apps/authoring-agent  # narrow the scan to a subtree
//   node scripts/upgrade-imports.mjs --include-prerelease
//   node scripts/upgrade-imports.mjs --output=json         # the CLI's result envelope on stdout
//
// Flags are forwarded verbatim to `telo upgrade`; positionals narrow the roots that are scanned — so
// a flag taking a value is written `--flag=value`. This script's own lines go to stderr, leaving
// stdout to the CLI.
// Env: TELO_CLI overrides the command used to run the CLI (default: bun, falling back to node).

import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const TELO = join(ROOT, "telo");
const DEFAULT_ROOTS = ["apps", "provisioners"];

// `.telo` holds the manifest/npm caches — copies of PUBLISHED manifests, whose pins are the
// artifact's own and are not ours to rewrite. The rest are ordinary build/vendor noise.
const SKIP_DIRS = new Set([".telo", "node_modules", "dist", ".git", "target", "public"]);

/** Every `.yaml`/`.yml` under `dir`, minus the skipped subtrees. */
function walk(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (SKIP_DIRS.has(entry.name)) continue;
      walk(join(dir, entry.name), out);
    } else if (entry.isFile() && /\.ya?ml$/.test(entry.name)) {
      out.push(join(dir, entry.name));
    }
  }
  return out;
}

// A module doc's `imports:` is a top-level key, so it sits at column 0. Matching the raw text
// rather than parsing keeps this independent of the custom YAML tags (`!ref`, `!cel`) a real
// parse would need registered.
const hasImports = (file) => /^imports:/m.test(readFileSync(file, "utf-8"));

/** How to run telo's CLI: bun on the TypeScript entry, else the built Node bin. */
function resolveCli() {
  if (process.env.TELO_CLI) {
    const parts = process.env.TELO_CLI.split(" ").filter(Boolean);
    return { command: parts[0], prefix: parts.slice(1) };
  }
  const bun = spawnSync("bun", ["--version"], { stdio: "ignore" });
  if (bun.status === 0) return { command: "bun", prefix: [join(TELO, "cli/nodejs/bin/telo.ts")] };

  const nodeBin = join(TELO, "cli/nodejs/bin/telo.mjs");
  if (!existsSync(join(TELO, "cli/nodejs/dist/cli.js"))) {
    console.error(
      "bun is not on PATH and telo/cli/nodejs/dist is not built.\n" +
        "Run `pnpm install`, install bun, or set TELO_CLI.",
    );
    process.exit(1);
  }
  return { command: process.execPath, prefix: [nodeBin] };
}

const args = process.argv.slice(2);
const flags = args.filter((a) => a.startsWith("-"));
const roots = args.filter((a) => !a.startsWith("-"));

const scanRoots = (roots.length > 0 ? roots : DEFAULT_ROOTS).map((r) => resolve(ROOT, r));
for (const dir of scanRoots) {
  if (!existsSync(dir) || !statSync(dir).isDirectory()) {
    console.error(`not a directory: ${relative(ROOT, dir) || dir}`);
    process.exit(1);
  }
}

const manifests = scanRoots
  .flatMap((dir) => walk(dir))
  .filter(hasImports)
  .sort()
  .map((f) => relative(ROOT, f));

if (manifests.length === 0) {
  console.error("No manifests with an `imports:` block found.");
  process.exit(0);
}

console.error(`Upgrading imports in ${manifests.length} manifest(s):`);
for (const m of manifests) console.error(`  ${m}`);

const { command, prefix } = resolveCli();
const result = spawnSync(command, [...prefix, "upgrade", "--recursive", ...flags, ...manifests], {
  cwd: ROOT,
  stdio: "inherit",
  maxBuffer: 256 * 1024 * 1024,
});
if (result.error) {
  console.error(result.error.message);
  process.exit(1);
}
process.exit(result.status ?? 1);
