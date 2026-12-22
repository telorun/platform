#!/usr/bin/env node
// Copies the Sustainable Use half out of a telo checkout into this repository:
// the program directories, the pages that document them and their release data,
// with every edit that repoints them. It owns only what it writes (see
// `import/imported-layout.mjs`), so running it again replaces the earlier import.
//
// The whole result is computed and checked before anything is written: a refusal
// leaves the tree as it was. It runs on Node built-ins alone, except that pinning published
// module imports takes telo's CLI, built by `pnpm install`.
//
// Usage: node scripts/import-from-telo.mjs [--from <telo checkout>]   (default: telo/)

import { realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { assertNoDanglingPaths } from "./import/dangling-paths.mjs";
import { repointImageContexts } from "./import/image-contexts.mjs";
import { ImportError } from "./import/import-error.mjs";
import { DIRECTORIES } from "./import/imported-layout.mjs";
import { addMovedPages } from "./import/moved-pages.mjs";
import { publishImports } from "./import/publish-imports.mjs";
import { addReleaseData } from "./import/release-data.mjs";
import { repointDependencies } from "./import/repoint-dependencies.mjs";
import { repointLinks } from "./import/repoint-links.mjs";
import {
  applyRewrites,
  assertNothingForbidden,
  FORBIDDEN,
  REWRITES,
} from "./import/rewrite-rules.mjs";
import { openSourceCheckout } from "./import/source-checkout.mjs";
import { writeTree } from "./import/write-tree.mjs";

const PLATFORM = realpathSync(resolve(dirname(fileURLToPath(import.meta.url)), ".."));

function sourceArgument() {
  try {
    const { values } = parseArgs({ options: { from: { type: "string" } } });
    return values.from === undefined ? join(PLATFORM, "telo") : resolve(values.from);
  } catch (err) {
    throw new ImportError(
      `${err.message}\nUsage: node scripts/import-from-telo.mjs [--from <telo checkout>]`,
    );
  }
}

async function run() {
  const source = openSourceCheckout(sourceArgument());
  if (source.root === PLATFORM) {
    throw new ImportError("--from names this repository; pass a telo checkout.");
  }

  /** platform path -> { content, executable, symlink, source (telo path) } */
  const tree = new Map();
  for (const directory of DIRECTORIES) {
    for (const path of source.filesUnder(directory)) {
      tree.set(path, { ...source.entry(path), source: path });
    }
  }
  addMovedPages(source, tree);
  addReleaseData(source, tree);
  applyRewrites(tree, REWRITES);
  repointDependencies(source, tree);
  repointImageContexts(source, tree);
  await publishImports(PLATFORM, source, tree);
  repointLinks(source, tree);
  assertNothingForbidden(tree, FORBIDDEN);
  assertNoDanglingPaths(PLATFORM, source, tree);

  const { written, removed } = writeTree(PLATFORM, tree);
  console.log(
    `Imported ${tree.size} files from telo ${source.commit} (${written} written, ${removed.length} removed).`,
  );
  for (const path of removed) console.log(`  removed ${path}`);
}

try {
  await run();
} catch (err) {
  if (!(err instanceof ImportError)) throw err;
  console.error(`import-from-telo: ${err.message}`);
  process.exit(1);
}
