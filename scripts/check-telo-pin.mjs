// Fails unless telo/ is pinned at the release commit of a published final release.
//
// Usage: node scripts/check-telo-pin.mjs

import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Fixed rather than read from .gitmodules, which a pull request can repoint.
const TELO = "https://github.com/telorun/telo.git";
// `<unit>@<version>` is on the release commit before anything publishes.
const UNIT_TAG = /^.+@\d+\.\d+\.\d+$/;
// Made only once npm and the modules have published.
const RELEASE_TAG = /^(v\d+\.\d+\.\d+|(packages|modules)-\d+\.\d+-\d+)$/;

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const git = (cwd, ...args) =>
  execFileSync("git", ["-C", cwd, ...args], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }).trim();

function pinnedCommit() {
  const entry = git(ROOT, "ls-files", "-s", "--", "telo");
  const match = /^160000 ([0-9a-f]+) 0\ttelo$/.exec(entry);
  if (!match) throw new Error(`telo/ is not a submodule entry in the index: '${entry}'`);
  return match[1];
}

/** `{ tag, commit }` of every tag in the clone. */
function tags(clone) {
  return git(clone, "for-each-ref", "--format=%(refname:strip=2) %(objectname) %(*objectname)", "refs/tags")
    .split("\n")
    .filter(Boolean)
    .map((line) => {
      const [tag, object, peeled] = line.split(" ");
      return { tag, commit: peeled || object };
    });
}

/** Why the pin is refused, or undefined when it is accepted. */
function refusal(clone, pin) {
  const all = tags(clone);
  if (!all.some(({ tag, commit }) => commit === pin && UNIT_TAG.test(tag))) {
    return "no final '<unit>@<version>' tag names it, so it is not a release commit.";
  }

  // A release tag names the release commit, or the publication commit on top of it.
  const released = all.filter(({ tag }) => RELEASE_TAG.test(tag)).map(({ commit }) => commit);
  const covered = git(clone, "log", "--no-walk", "--format=%H %P", ...released)
    .split("\n")
    .flatMap((line) => line.split(" ").slice(0, 2));
  if (!covered.includes(pin)) {
    return "no final 'v*', 'packages-*' or 'modules-*' tag covers it, so its release has not published.";
  }
}

const pin = pinnedCommit();
const clone = mkdtempSync(join(tmpdir(), "telo-pin-"));
try {
  git(ROOT, "clone", "--quiet", "--bare", "--filter=tree:0", TELO, clone);
  const reason = refusal(clone, pin);
  if (reason) {
    console.error(`check-telo-pin: telo/ is pinned at ${pin}: ${reason}`);
    process.exitCode = 1;
  } else {
    console.log(`check-telo-pin: telo/ is pinned at ${pin}, a published release.`);
  }
} finally {
  rmSync(clone, { recursive: true, force: true });
}
