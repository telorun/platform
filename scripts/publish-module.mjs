#!/usr/bin/env node
// Publishes the module artifact of a unit's `telo` row of `telo release order` (the authoring agent,
// a provisioner),
// to the destination the row names, when the registry does not hold its version yet. Idempotent: a
// re-run pushes only what an earlier one did not. A registry that cannot answer fails, never reads
// as "already published". The manifest is pushed without controllers, as every module is.
//
// Usage: node scripts/publish-module.mjs --unit <unit key> [--dry-run]     (the registry login is the ambient Docker one)

import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { releaseOrder } from "./release-units.mjs";
import { ROOT, TELO } from "./repository-root.mjs";

const CLI = join(TELO, "cli", "nodejs", "bin", "telo.mjs");

/** The `telo` row of `unit`, or a refusal naming what the order holds. */
export function moduleRow(order, unit) {
  const row = order.find((candidate) => candidate.key === unit && candidate.ecosystem === "telo");
  if (!row?.destination) throw new Error(`${unit} has no module row with a destination in the release order.`);
  return row;
}

/** The versions a registry holds of a module; a module it has never held lists as none. */
function publishedVersions(destination) {
  try {
    const out = execFileSync(process.execPath, [CLI, "module", "versions", destination, "--json"], { cwd: ROOT, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    const versions = JSON.parse(out.trim());
    if (!Array.isArray(versions)) throw new Error(`unexpected 'module versions' output for ${destination}: ${out.trim()}`);
    return versions;
  } catch (error) {
    if (/not found/i.test(`${error.stderr ?? ""}${error.stdout ?? ""}`)) return [];
    throw error;
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const args = process.argv.slice(2);
    const unit = args.includes("--unit") ? args[args.indexOf("--unit") + 1] : undefined;
    if (!unit) throw new Error("usage: publish-module.mjs --unit <unit key> [--dry-run]");
    const dryRun = args.includes("--dry-run");
    const row = moduleRow(releaseOrder(), unit);
    if (!dryRun && publishedVersions(row.destination).includes(row.version)) {
      console.log(`publish-module: ${row.destination} holds ${row.version} already.`);
    } else {
      console.log(`publish-module: ${row.destination} ${row.version}${dryRun ? " (dry run)" : ""}`);
      execFileSync(process.execPath, [CLI, "publish", "--skip-controllers", ...(dryRun ? ["--dry-run"] : []), row.destination, join(row.path, "telo.yaml")], { cwd: ROOT, stdio: "inherit" });
    }
  } catch (error) {
    console.error(`::error::publish-module: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
