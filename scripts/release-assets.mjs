#!/usr/bin/env node
// What a GitHub release page holds. Each release names every asset it may carry, and anything else
// — a stray executable or script a job left in the directory it attaches from — fails the run, at
// the files about to be attached and again at the release itself. The release is a draft until its
// files are attached and checked, and is published only then, so a page never shows a partial set.
//
//   check          the files of a directory against the unit's list: none outside it, and (unless
//                  --allow-missing) every one of it present.
//   check-release  the same over the assets the release holds now, a draft or published (--published
//                  also fails a draft).
//   publish        creates the draft when it is missing, attaches the directory's files (replacing
//                  those of the same name), checks the release's assets, then publishes it.
//
// Usage: node scripts/release-assets.mjs check --unit <key> --version <v> --dir <dir> [--allow-missing]
//        GH_TOKEN=… GH_REPO=owner/repo node scripts/release-assets.mjs check-release --unit <key> --version <v> [--published]
//        GH_TOKEN=… GH_REPO=owner/repo node scripts/release-assets.mjs publish --unit <key> --version <v>
//          --dir <dir> --title <text> --notes <file>

import { execFileSync } from "node:child_process";
import { readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { pinnedArchives } from "./agent-release-files.mjs";
import { INSTALL_FILES } from "./control-plane-files.mjs";
import { INSTALL_SCRIPTS } from "./studio-release.mjs";
import { TARGETS, executableName, INSTALLERS } from "./studio-server-release.mjs";

const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Studio's builds, the desktop installers and the web build, one slot each, by the name Tauri gives a bundle of `telo-studio`. */
export const DESKTOP_SLOTS = (version) => [
  { slot: "macOS arm64 .dmg", pattern: new RegExp(`^telo-studio_${escape(version)}_aarch64\\.dmg$`) },
  { slot: "macOS x64 .dmg", pattern: new RegExp(`^telo-studio_${escape(version)}_x64\\.dmg$`) },
  { slot: "Windows .msi", pattern: new RegExp(`^telo-studio_${escape(version)}_x64_[A-Za-z-]+\\.msi$`) },
  { slot: "Windows NSIS .exe", pattern: new RegExp(`^telo-studio_${escape(version)}_x64-setup\\.exe$`) },
  { slot: "Linux .AppImage", pattern: new RegExp(`^telo-studio_${escape(version)}_amd64\\.AppImage$`) },
  { slot: "Linux .deb", pattern: new RegExp(`^telo-studio_${escape(version)}_amd64\\.deb$`) },
  { slot: "studio-web.tar.gz", pattern: /^studio-web\.tar\.gz$/ },
];

/** The slots of a unit's release: each is filled by exactly one asset, and an asset fitting no slot is a stray. */
export function slotsOf(unit, version, { archives = pinnedArchives } = {}) {
  const exact = (name) => ({ slot: name, pattern: new RegExp(`^${escape(name)}$`) });
  switch (unit) {
    case "apps/control-plane":
      return [
        ...INSTALL_FILES.map((file) => file.name),
        "THIRD_PARTY_NOTICES",
        "release.dsse.json",
        "release-keys.dsse.json",
        "checksums.txt",
        ...["amd64", "arm64"].flatMap((arch) => [`telo-agent-${version}-linux-${arch}`, `telo-control-plane-${version}-linux-${arch}.tar`]),
        ...archives().flatMap((archive) => archive.files.map((file) => file.name)),
      ].map(exact);
    case "apps/studio-server":
      return [...TARGETS.map((target) => executableName(version, target)), ...INSTALLERS, "checksums.txt"].map(exact);
    case "apps/studio":
      return [...DESKTOP_SLOTS(version), ...[...INSTALL_SCRIPTS, "checksums.txt"].map(exact)];
    default:
      throw new Error(`${unit} has no GitHub release; use apps/control-plane, apps/studio-server or apps/studio.`);
  }
}

/** What is wrong with `names` as the assets of the unit's release: strays, doubles and, unless `allowMissing`, absences. */
export function assetProblems({ unit, version, names, allowMissing = false, archives }) {
  const slots = slotsOf(unit, version, { archives });
  const problems = [];
  const stray = names.filter((name) => !slots.some((slot) => slot.pattern.test(name)));
  if (stray.length > 0) problems.push(`not an asset of ${unit}@${version}: ${stray.join(", ")}`);
  for (const { slot, pattern } of slots) {
    const filling = names.filter((name) => pattern.test(name));
    if (filling.length > 1) problems.push(`${slot} is filled ${filling.length} times: ${filling.join(", ")}`);
    if (filling.length === 0 && !allowMissing) problems.push(`${slot} is missing`);
  }
  return problems;
}

/** The names of the regular files of `dir`; a directory inside it is a stray too. */
export function filesOf(dir) {
  return readdirSync(dir).map((name) => (statSync(join(dir, name)).isFile() ? name : `${name}/`));
}

const gh = (...args) => execFileSync("gh", args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 64 * 1024 * 1024 });

/** The release `tag` as the API lists it (a draft included), or undefined. */
function releaseOf(repository, tag) {
  const pages = JSON.parse(gh("api", "--paginate", "--slurp", `repos/${repository}/releases?per_page=100`)).flat();
  return pages.find((release) => release.tag_name === tag);
}

function argument(args, name, required = true) {
  const at = args.indexOf(`--${name}`);
  const value = at === -1 ? undefined : args[at + 1];
  if (required && !value) throw new Error(`--${name} is required.`);
  return value;
}

function refuse(problems, where) {
  if (problems.length > 0) throw new Error(`${where}:\n  - ${problems.join("\n  - ")}`);
}

function main() {
  const [command, ...args] = process.argv.slice(2);
  const unit = argument(args, "unit");
  const version = argument(args, "version");
  const tag = `${unit}@${version}`;
  if (command === "check") {
    const dir = argument(args, "dir");
    const names = filesOf(dir);
    refuse(assetProblems({ unit, version, names, allowMissing: args.includes("--allow-missing") }), `${dir} is not the set of ${tag}`);
    console.log(`release-assets: ${names.length} file(s) of ${dir} are the assets of ${tag}.`);
    return;
  }
  const repository = process.env.GH_REPO;
  if (!repository) throw new Error("GH_REPO is not set.");
  if (command === "check-release") {
    const release = releaseOf(repository, tag);
    if (!release) throw new Error(`there is no GitHub release ${tag}.`);
    const problems = assetProblems({ unit, version, names: release.assets.map((asset) => asset.name) });
    if (args.includes("--published") && release.draft) problems.push("the release is still a draft");
    refuse(problems, `the release ${tag} (${release.draft ? "a draft" : "published"})`);
    console.log(`release-assets: ${tag} holds exactly its ${release.assets.length} assets${release.draft ? " (a draft)" : ""}.`);
    return;
  }
  if (command === "publish") {
    const [dir, title, notes] = [argument(args, "dir"), argument(args, "title"), argument(args, "notes")];
    const names = filesOf(dir);
    refuse(assetProblems({ unit, version, names }), `${dir} is not the set of ${tag}`);
    if (!releaseOf(repository, tag)) gh("release", "create", tag, "--repo", repository, "--verify-tag", "--draft", "--latest=false", "--title", title, "--notes-file", notes);
    gh("release", "upload", tag, "--repo", repository, "--clobber", ...names.map((name) => join(dir, name)));
    const held = releaseOf(repository, tag).assets.map((asset) => asset.name);
    refuse(assetProblems({ unit, version, names: held }), `the release ${tag} after the upload`);
    gh("release", "edit", tag, "--repo", repository, "--draft=false", "--latest=false");
    console.log(`release-assets: ${tag} published with ${held.length} assets.`);
    return;
  }
  throw new Error(`unknown command '${command ?? ""}'; use check, check-release or publish.`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    main();
  } catch (error) {
    console.error(`::error::release-assets: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
