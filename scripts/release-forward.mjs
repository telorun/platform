#!/usr/bin/env node
// Whether a release may move a shared pointer — an image's `latest`, the telo.sh redirects, the
// Studio pages — forward only. The comparison is against this repository's own unit tags
// (`<unit key>@<version>`), so it needs no registry credential and answers the same for every
// pointer: a pointer moves to a version when no tag of the unit names a higher one. Re-running an
// old release therefore moves nothing.
//
// Usage: node scripts/release-forward.mjs --unit <unit key> --version <v>      writes `forward` as a step output

import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { setOutput } from "./release-actions-output.mjs";
import { ROOT } from "./repository-root.mjs";

const VERSION = /^(\d+)\.(\d+)\.(\d+)$/;

/** Order of two final versions, negative when `a` is the lower. */
export function compareVersions(a, b) {
  const left = VERSION.exec(a);
  const right = VERSION.exec(b);
  if (!left || !right) throw new Error(`'${VERSION.test(a) ? b : a}' is not a final version (major.minor.patch).`);
  for (let part = 1; part <= 3; part++) {
    const difference = Number(left[part]) - Number(right[part]);
    if (difference !== 0) return difference;
  }
  return 0;
}

/** Whether `version` may move the unit's pointers: no tag of `unit` among `tags` names a higher one. */
export function movesForward({ unit, version, tags }) {
  const prefix = `${unit}@`;
  return !tags
    .filter((tag) => tag.startsWith(prefix))
    .map((tag) => tag.slice(prefix.length))
    .some((other) => VERSION.test(other) && compareVersions(other, version) > 0);
}

/** Every tag of `unit` in this checkout. */
export function unitTagsOf(unit, cwd = ROOT) {
  return execFileSync("git", ["tag", "--list", `${unit}@*`], { cwd, encoding: "utf8" }).split("\n").filter(Boolean);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const args = process.argv.slice(2);
    const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
    const [unit, version] = [flag("--unit"), flag("--version")];
    if (!unit || !version) throw new Error("usage: release-forward.mjs --unit <unit key> --version <v>");
    const forward = movesForward({ unit, version, tags: unitTagsOf(unit) });
    console.log(`release-forward: ${unit}@${version} ${forward ? "moves" : "leaves"} the pointers.`);
    setOutput("forward", forward);
  } catch (error) {
    console.error(`::error::release-forward: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
