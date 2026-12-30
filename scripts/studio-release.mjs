#!/usr/bin/env node
// The files of Studio's release, `apps/studio@<version>`, that are made from its builds: beside the desktop
// installers and the web build already in `--dir`, `checksums.txt` listing each of them (`sha256sum -c` reads
// it), and `studio.sh` and `studio.ps1` with the version and the address of the release's files in place.
//
// Usage: node scripts/studio-release.mjs files --version <v> --dir <dir>

import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { checksumsOf } from "./agent-release-files.mjs";
import { renderInstaller } from "./release-installers.mjs";
import { ROOT } from "./repository-root.mjs";

export const UNIT = "apps/studio";
export const INSTALL_SCRIPTS = ["studio.sh", "studio.ps1"];

/** An install script of the release of `version`. */
export const installScript = (name, version) =>
  renderInstaller({ text: readFileSync(join(ROOT, UNIT, "install", name), "utf8"), name, prefix: "TELO_STUDIO", unit: UNIT, version });

function files({ version, dir }) {
  const made = [...INSTALL_SCRIPTS, "checksums.txt"];
  const builds = readdirSync(dir).filter((name) => !made.includes(name)).sort();
  if (builds.length === 0) throw new Error(`${dir} holds no build.`);
  writeFileSync(join(dir, "checksums.txt"), checksumsOf(builds.map((name) => ({ name, bytes: readFileSync(join(dir, name)) }))));
  for (const name of INSTALL_SCRIPTS) writeFileSync(join(dir, name), installScript(name, version), { mode: 0o755 });
  console.log(`studio-release: ${made.join(", ")} of ${version} beside ${builds.length} builds.`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const [command, ...args] = process.argv.slice(2);
    const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
    const [version, dir] = [flag("--version"), flag("--dir")];
    if (command !== "files" || !version || !dir) throw new Error("usage: studio-release.mjs files --version <v> --dir <dir>");
    files({ version, dir });
  } catch (error) {
    console.error(`::error::studio-release: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
