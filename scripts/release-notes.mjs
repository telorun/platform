#!/usr/bin/env node
// The body of a GitHub release, from the changelog entries of the units it names at their version,
// grouped by change so a change written into two units reads once, and the sentences that say what
// the release's assets are.
//
// Usage: node scripts/release-notes.mjs --unit <unit key> --version <v>       env GITHUB_REPOSITORY

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { ROOT } from "./repository-root.mjs";

const KIND_ORDER = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"];

/** The units one release page documents: the control plane's release group shares one version and one page. */
export const NOTED_UNITS = {
  "apps/control-plane": ["apps/control-plane", "apps/agent"],
  "apps/studio-server": ["apps/studio-server"],
  "apps/studio": ["apps/studio"],
};

/** The section of a unit's CHANGELOG for exactly `version`: everything under its
 *  `## <version> - <date>` heading (or `## <version>`), up to the next one. */
export function changelogSection(text, version) {
  const escaped = version.replace(/[.+]/g, (c) => `\\${c}`);
  const start = text.search(new RegExp(`^## ${escaped}(?: - .*)?\\s*$`, "m"));
  if (start === -1) return "";
  const rest = text.slice(start);
  const next = rest.slice(1).search(/^## /m);
  return next === -1 ? rest : rest.slice(0, next + 1);
}

/** A section's entries, `{ kind, body }`: each `* ` bullet under a `### <Kind>` heading, its continuation lines included. */
export function entriesIn(section) {
  const entries = [];
  let kind;
  let current;
  const flush = () => {
    if (current) entries.push({ kind: current.kind, body: current.lines.join("\n").trim() });
    current = undefined;
  };
  for (const line of section.split("\n")) {
    const heading = /^### (\w+)\s*$/.exec(line);
    if (heading) {
      flush();
      kind = heading[1];
      continue;
    }
    if (/^## /.test(line)) continue;
    const bullet = /^[*-] (.*)$/.exec(line);
    if (bullet && kind) {
      flush();
      current = { kind, lines: [bullet[1]] };
      continue;
    }
    if (current) current.lines.push(line.replace(/^ {2}/, ""));
  }
  flush();
  return entries.filter((entry) => entry.body !== "");
}

/** The release body over `units` (`{ key, version }`), `readChangelog(key)` answering each unit's CHANGELOG text or undefined. */
export function renderBody({ units, readChangelog, repository, tag }) {
  const changes = new Map();
  for (const unit of units) {
    for (const entry of entriesIn(changelogSection(readChangelog(unit.key) ?? "", unit.version))) {
      const id = `${entry.kind}\n${entry.body}`;
      const change = changes.get(id) ?? { ...entry, units: [] };
      if (!change.units.includes(unit.key)) change.units.push(unit.key);
      changes.set(id, change);
    }
  }
  const out = ["### Units", "", "| Unit | Version |", "| --- | --- |"];
  for (const unit of units) out.push(`| \`${unit.key}\` | ${unit.version} |`);
  const kinds = [...KIND_ORDER, ...new Set([...changes.values()].map((c) => c.kind).filter((k) => !KIND_ORDER.includes(k)))];
  for (const kind of kinds) {
    const group = [...changes.values()].filter((change) => change.kind === kind);
    if (group.length === 0) continue;
    out.push("", `### ${kind}`);
    for (const change of group) out.push("", `${change.body} — ${change.units.map((key) => `\`${key}\``).join(", ")}`);
  }
  if (changes.size === 0) out.push("", "Released to pick up changes in what these units ship; see the changelogs below.");
  const links = units.map((unit) => `[${unit.key}](https://github.com/${repository}/blob/${tag}/${unit.key}/CHANGELOG.md)`);
  out.push("", "---", "", `Changelogs: ${links.join(" · ")}`);
  return out.join("\n");
}

/** What each release page says of its assets, after the changes. */
export const ASSET_NOTES = {
  "apps/control-plane": (version) =>
    [
      "## Agent programs",
      "",
      `The native agent's programs are assets of this release, with no tag of their own: \`telo-agent-${version}-linux-amd64\` and \`telo-agent-${version}-linux-arm64\`, the pinned Caddy and lego archives for both architectures, and \`checksums.txt\` listing them. A control plane serves them at \`/agent/download/{file}\`.`,
    ].join("\n"),
  "apps/studio-server": (version) =>
    `## Install\n\n\`curl -fsSL https://telo.sh/studio-server.sh | sh\` (macOS, Linux) or \`irm https://telo.sh/studio-server.ps1 | iex\` (Windows) installs and starts \`telo-studio-server ${version}\`. The assets are \`telo-studio-server-${version}-linux-{amd64,arm64}-{gnu,musl}\`, \`-darwin-{amd64,arm64}\` and \`-windows-{amd64,arm64}.exe\`, and \`checksums.txt\`; a machine that cannot reach GitHub from the script downloads the asset for its system and \`checksums.txt\`, checks it with \`sha256sum -c --ignore-missing checksums.txt\`, and runs it.`,
  "apps/studio": () =>
    [
      "## Install",
      "",
      "`curl -fsSL https://telo.sh/studio.sh | sh` (macOS, Linux) or `irm https://telo.sh/studio.ps1 | iex` (Windows) installs the newest desktop build for the current user and opens it.",
      "",
      "## Downloads",
      "",
      "| Platform | Assets |",
      "| --- | --- |",
      "| macOS (Apple Silicon) | `.dmg` |",
      "| macOS (Intel) | `.dmg` |",
      "| Windows | `.msi` and `-setup.exe` |",
      "| Linux | `.AppImage` and `.deb` |",
      "| Any | `studio-web.tar.gz`, the web build |",
      "",
      "`checksums.txt` lists the SHA-256 of each; `sha256sum -c --ignore-missing checksums.txt` checks a download.",
      "",
      "Each desktop build carries the `telo-studio-server` of this release, which runs applications with the `telo` it bundles, so a local run needs no separate install and no Docker.",
      "",
      "> These are **unsigned** builds: macOS Gatekeeper and Windows SmartScreen warn on first launch.",
    ].join("\n"),
};

const TITLES = { "apps/control-plane": "Control plane", "apps/studio-server": "Studio server", "apps/studio": "Studio" };

/** The title of a unit's release page. */
export const titleOf = (unit, version) => `${TITLES[unit]} ${version}`;

/** The notes of release `unit` at `version`: the changes, then what its assets are. */
export function notesOf({ unit, version, repository, readChangelog }) {
  if (!NOTED_UNITS[unit]) throw new Error(`${unit} has no GitHub release; use ${Object.keys(NOTED_UNITS).join(", ")}.`);
  const body = renderBody({
    units: NOTED_UNITS[unit].map((key) => ({ key, version })),
    repository,
    tag: `${unit}@${version}`,
    readChangelog,
  });
  return `${body}\n\n${ASSET_NOTES[unit](version)}`;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const args = process.argv.slice(2);
    const flag = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
    const [unit, version] = [flag("--unit"), flag("--version")];
    if (!unit || !version) throw new Error("usage: release-notes.mjs --unit <unit key> --version <v>");
    const repository = process.env.GITHUB_REPOSITORY;
    if (!repository) throw new Error("GITHUB_REPOSITORY is not set.");
    const readChangelog = (key) => {
      const file = join(ROOT, key, "CHANGELOG.md");
      return existsSync(file) ? readFileSync(file, "utf8") : undefined;
    };
    process.stdout.write(`${notesOf({ unit, version, repository, readChangelog })}\n`);
  } catch (error) {
    console.error(`::error::release-notes: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
