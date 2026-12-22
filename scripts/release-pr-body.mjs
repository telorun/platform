#!/usr/bin/env node
// The body of the release pull request: a line saying that merging it releases and pointing to
// the diff, then the plan's document `telo release apply -o markdown` wrote.
//
// GitHub refuses a body over 65536 characters rather than truncating it, so the document's budget
// is that limit less what precedes it and the headroom the PR action appends: `--budget` prints it
// for the apply's `--max-length`, and the planner shortens the document in stated stages to fit.
//
// Usage: node scripts/release-pr-body.mjs --budget
//        node scripts/release-pr-body.mjs <document.md> [> body.md]

import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

/** GitHub's limit on a pull request body. */
export const BODY_LIMIT = 65_536;

/** Room left for what `create-pull-request` appends to the body. */
export const ACTION_HEADROOM = 536;

const INTRO =
  "Merging this releases the units below: nothing else does. Each unit's version, its CHANGELOG and `.changes/ledger.yaml` are in this PR's diff.";

const bodyHead = () => `${INTRO}\n\n`;

/** The most code points the plan's document may take. */
export function documentBudget() {
  return BODY_LIMIT - ACTION_HEADROOM - [...bodyHead()].length;
}

export function composeReleasePrBody({ document }) {
  return `${bodyHead()}${document}`;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const args = process.argv.slice(2);
    if (args.includes("--budget")) {
      process.stdout.write(`${documentBudget()}\n`);
    } else {
      const [documentFile] = args.filter((arg) => !arg.startsWith("--"));
      if (!documentFile) throw new Error("usage: release-pr-body.mjs <document.md> | --budget");
      process.stdout.write(composeReleasePrBody({ document: readFileSync(documentFile, "utf8") }));
    }
  } catch (error) {
    console.error(`::error::release-pr-body: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
