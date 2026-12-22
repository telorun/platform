#!/usr/bin/env node
// The release units a release commit released, read from the commit itself.
//
// What moved is `.changes/ledger.yaml` against the commit's first parent: `telo release apply`
// records every unit it versions there, so the ledger, not a diff of manifests, says which
// units a commit released and at which version. Each moved unit is then given one row per
// package it ships, from `telo release order`: `{ key, name, version, ecosystem, tag }`,
// `name` being what the ecosystem publishes it as (the crate, or the image, chart or module
// destination) and `tag` the unit tag the order row renders (`apps/studio@0.50.0`).
//
// Usage: node scripts/release-units.mjs --commit <sha> [--base <rev>]    (the base is the first parent unless given)
//        writes `units` (JSON) as a step output; run in a checkout of that commit

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { parse } from "yaml";
import { setOutput } from "./release-actions-output.mjs";
import { ROOT, TELO } from "./repository-root.mjs";

export const LEDGER = ".changes/ledger.yaml";

function git(cwd, ...args) {
  return execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 64 * 1024 * 1024 });
}

/** Each unit's recorded version at `rev`; empty when the ledger is absent there. */
export function ledgerVersionsAt(cwd, rev) {
  let text;
  try {
    text = git(cwd, "show", `${rev}:${LEDGER}`);
  } catch {
    return new Map();
  }
  const units = parse(text)?.units ?? {};
  return new Map(Object.entries(units).map(([key, entry]) => [key, entry?.version]));
}

/** The units `commit` moved against `base` (its first parent by default): `[{ key, version }]`. */
export function movedVersions({ cwd = ROOT, commit, base = `${commit}^` }) {
  const before = ledgerVersionsAt(cwd, base);
  const moved = [];
  for (const [key, version] of ledgerVersionsAt(cwd, commit)) {
    if (version !== undefined && version !== before.get(key)) moved.push({ key, version });
  }
  return moved.sort((a, b) => a.key.localeCompare(b.key));
}

/** What a row of `telo release order` publishes as. */
export function publishedName(row, read = (file) => readFileSync(join(ROOT, file), "utf8")) {
  switch (row.ecosystem) {
    case "cargo":
      return /^\[package\][^[]*?^name\s*=\s*"([^"]+)"/ms.exec(read(`${row.path}/Cargo.toml`))?.[1] ?? row.path;
    case undefined:
      return row.key;
    default:
      return row.destination ?? row.path;
  }
}

/** One row per package of every unit `moved` names, in publish order. */
export function movedUnits({ moved, order, read }) {
  const versions = new Map(moved.map((unit) => [unit.key, unit.version]));
  return order
    .filter((row) => versions.has(row.key))
    .map((row) => ({
      key: row.key,
      name: publishedName(row, read),
      version: versions.get(row.key),
      ...(row.ecosystem ? { ecosystem: row.ecosystem } : {}),
      ...(row.tag ? { tag: row.tag } : {}),
    }));
}

/** `telo release order`, from the CLI in `telo/`. */
export function releaseOrder({ cwd = ROOT } = {}) {
  return JSON.parse(
    execFileSync(process.execPath, [join(TELO, "cli", "nodejs", "bin", "telo.mjs"), "release", "order", "-o", "json"], {
      cwd,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      maxBuffer: 64 * 1024 * 1024,
    }),
  ).order;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const flag = (name) => (process.argv.includes(name) ? process.argv[process.argv.indexOf(name) + 1] : undefined);
    const commit = flag("--commit");
    if (!commit) throw new Error("usage: release-units.mjs --commit <sha> [--base <rev>]");
    const units = movedUnits({ moved: movedVersions({ commit, base: flag("--base") }), order: releaseOrder() });
    setOutput("units", JSON.stringify(units));
    console.log(`release-units: ${commit.slice(0, 12)} released ${units.length} package(s) of ${new Set(units.map((u) => u.key)).size} unit(s).`);
  } catch (error) {
    console.error(`::error::release-units: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
