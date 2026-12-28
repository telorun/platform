#!/usr/bin/env node
/**
 * The license check.
 *
 * Everything here is under the Sustainable Use License: the root `LICENSE` holds it,
 * and every directory under `apps/`, `packages/` and `provisioners/` carries the same text. Fails when:
 *
 * - the root `LICENSE` is missing or is not the Sustainable Use text;
 * - a directory under `apps/`, `packages/` or `provisioners/` has no `LICENSE`, or one that differs from the root's;
 * - an npm package declares anything but "SEE LICENSE IN <path>" naming its directory's `LICENSE`;
 * - a crate declares no `license-file`, an SPDX `license` (MIT included), or a file other than its
 *   directory's `LICENSE`.
 *
 * The `telo/` submodule is Telo's own and is not read.
 */

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const CONTAINERS = ["apps", "packages", "provisioners"];
const HEADING = "# SUSTAINABLE USE LICENSE";
const NOT_A_PACKAGE = /(^|\/)(node_modules|tests|__fixtures__)\//;

const tracked = execFileSync("git", ["ls-files", "--cached", "--others", "--exclude-standard"], {
  cwd: repoRoot,
  encoding: "utf8",
  maxBuffer: 1 << 28,
})
  .split("\n")
  .filter((file) => file && !file.startsWith("telo/") && existsSync(join(repoRoot, file)));

const read = (file) => readFileSync(join(repoRoot, file), "utf8");
const failures = [];

if (!existsSync(join(repoRoot, "LICENSE"))) {
  console.error("✗ LICENSE is missing.");
  process.exit(1);
}
const rootText = read("LICENSE");
if (!rootText.startsWith(HEADING)) failures.push(`LICENSE does not start with "${HEADING}".`);

const directories = new Set();
for (const file of tracked) {
  const [top, child, ...rest] = file.split("/");
  if (CONTAINERS.includes(top) && rest.length > 0) directories.add(`${top}/${child}`);
}
for (const dir of directories) {
  const file = posix.join(dir, "LICENSE");
  if (!existsSync(join(repoRoot, file))) failures.push(`${dir}/ has no LICENSE of its own.`);
  else if (read(file) !== rootText) failures.push(`${file} differs from the root LICENSE.`);
}

const directoryOf = (file) => [...directories].find((dir) => file.startsWith(`${dir}/`));

const packages = tracked.filter((file) => posix.basename(file) === "package.json" && !NOT_A_PACKAGE.test(file));
for (const file of packages) {
  const pkg = JSON.parse(read(file));
  const dir = directoryOf(file);
  if (!dir) continue;
  const pointed = /^SEE LICENSE IN (.+)$/.exec(pkg.license ?? "")?.[1];
  const expected = posix.join(dir, "LICENSE");
  if (!pointed || posix.join(posix.dirname(file), pointed) !== expected) {
    failures.push(`${file} declares ${JSON.stringify(pkg.license)}; it must declare "SEE LICENSE IN <path>" naming ${expected}.`);
  }
}

const crates = tracked.filter((file) => posix.basename(file) === "Cargo.toml" && /^\[package\]/m.test(read(file)));
for (const file of crates) {
  const text = read(file);
  const dir = directoryOf(file);
  if (!dir) continue;
  const spdx = text.match(/^license = "([^"]*)"/m)?.[1];
  const licenseFile = text.match(/^license-file = "([^"]*)"/m)?.[1];
  const expected = posix.join(dir, "LICENSE");
  if (spdx) failures.push(`${file} declares license = "${spdx}"; it must declare license-file naming ${expected}.`);
  else if (!licenseFile || posix.join(posix.dirname(file), licenseFile) !== expected) {
    failures.push(`${file} must declare license-file naming ${expected}.`);
  }
}

if (failures.length > 0) {
  for (const failure of failures) console.error(`✗ ${failure}`);
  console.error(`\n${failures.length} license ${failures.length === 1 ? "problem" : "problems"}.`);
  process.exit(1);
}
console.log(`licenses ok — ${directories.size} directories, ${packages.length} packages, ${crates.length} crates, all Sustainable Use.`);
