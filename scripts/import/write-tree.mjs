// Makes platform's imported paths hold exactly the planned tree. A file platform's
// git neither tracks nor would add (node_modules, dist, target, a staged copy) is
// ignored, so it is never removed.
//
// Nothing git has no record of is destroyed: a file to be removed or replaced must
// be as HEAD holds it, or, before platform's first commit, as the index does.

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  readdirSync,
  rmdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, posix } from "node:path";

import { ImportError } from "./import-error.mjs";
import { OWNED_DIRECTORIES, OWNED_FILES } from "./imported-layout.mjs";
import { git } from "./source-checkout.mjs";

/** The files under the owned paths that platform's git holds or would add. */
function ownedFiles(platform) {
  const listed = git(platform, [
    "ls-files",
    "-z",
    "--cached",
    "--others",
    "--exclude-standard",
    "--",
    ...OWNED_DIRECTORIES,
    ...OWNED_FILES,
  ]);
  return new Set(listed.split("\0").filter(Boolean));
}

// ENOTDIR: a parent of `path` is still the file a directory is about to replace.
const stat = (path) => {
  try {
    return lstatSync(path, { throwIfNoEntry: false });
  } catch (err) {
    if (err.code !== "ENOTDIR") throw err;
    return undefined;
  }
};

function holds(absolute, entry) {
  const present = stat(absolute);
  if (!present) return false;
  if (entry.symlink) {
    return present.isSymbolicLink() && readlinkSync(absolute) === entry.content.toString("utf8");
  }
  if (!present.isFile()) return false;
  const executable = (present.mode & 0o111) !== 0;
  // Windows has no executable bit to compare.
  if (process.platform !== "win32" && executable !== entry.executable) return false;
  return readFileSync(absolute).equals(entry.content);
}

function removeEmptyParents(platform, path) {
  for (let dir = dirname(path); dir !== "."; dir = dirname(dir)) {
    const absolute = join(platform, dir);
    if (!stat(absolute)) continue;
    if (readdirSync(absolute).length > 0) return;
    rmdirSync(absolute);
  }
}

/** The planned files platform's git would not add, judged before any is written:
 *  by its own exclude settings and the `.gitignore` files as they will stand. */
function ignoredByPlatform(platform, tree) {
  const rules = new Map(
    git(platform, ["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
      .split("\0")
      .filter((path) => posix.basename(path) === ".gitignore" && stat(join(platform, path)))
      .filter((path) => !OWNED_DIRECTORIES.some((directory) => path.startsWith(`${directory}/`)))
      .map((path) => [path, readFileSync(join(platform, path))]),
  );
  for (const [path, entry] of tree) {
    if (posix.basename(path) === ".gitignore") rules.set(path, entry.content);
  }
  const gitDirectory = git(platform, ["rev-parse", "--absolute-git-dir"]).trim();
  const planned = mkdtempSync(join(tmpdir(), "platform-import-"));
  try {
    for (const [path, content] of rules) {
      mkdirSync(dirname(join(planned, path)), { recursive: true });
      writeFileSync(join(planned, path), content);
    }
    const args = [`--git-dir=${gitDirectory}`, `--work-tree=${planned}`, "check-ignore"];
    const paths = [...tree.keys()].map((path) => `${path}\0`).join("");
    // Exit status 1 is check-ignore's "none of them".
    const found = spawnSync("git", [...args, "--no-index", "-z", "--stdin"], {
      cwd: planned,
      input: paths,
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
    });
    if (found.status !== 0 && found.status !== 1) {
      throw new ImportError(
        `'git check-ignore' failed: ${String(found.error?.message ?? found.stderr).trim()}`,
      );
    }
    return found.stdout.split("\0").filter(Boolean);
  } finally {
    rmSync(planned, { recursive: true, force: true });
  }
}

/** The owned files whose content on disk git has no record of. */
function unrecorded(platform) {
  const committed =
    spawnSync("git", ["-C", platform, "rev-parse", "--verify", "--quiet", "HEAD"]).status === 0;
  const records = git(platform, [
    "status",
    "--porcelain",
    "-z",
    "--no-renames",
    "--untracked-files=all",
    "--",
    ...OWNED_DIRECTORIES,
    ...OWNED_FILES,
  ])
    .split("\0")
    .filter(Boolean);
  // The second status column is the working tree against the index.
  const paths = records
    .filter((record) => committed || record[1] !== " ")
    .map((record) => record.slice(3));
  return { committed, paths: new Set(paths) };
}

export function writeTree(platform, tree) {
  const ignored = ignoredByPlatform(platform, tree);
  if (ignored.length > 0) {
    throw new ImportError(
      "Platform's git ignores files the import would write, so a commit would lose them. Fix the " +
        `ignore rule (git check-ignore --no-index -v <path>):\n  ${ignored.join("\n  ")}`,
    );
  }

  const removed = [...ownedFiles(platform)].filter(
    (path) => !tree.has(path) && stat(join(platform, path)),
  );
  const changed = [...tree].filter(([path, entry]) => !holds(join(platform, path), entry));

  const { committed, paths } = unrecorded(platform);
  const lost = [
    ...removed.filter((path) => paths.has(path)).map((path) => `  remove  ${path}`),
    ...changed.filter(([path]) => paths.has(path) && stat(join(platform, path)))
      .map(([path]) => `  replace ${path}`),
  ];
  if (lost.length > 0) {
    const record = committed
      ? "has uncommitted work in files the import would destroy. Commit or move it"
      : "has no commit yet, and holds files the import would destroy that git has no record of. " +
        "Commit, stage or move them";
    throw new ImportError(`Platform ${record}, then run again:\n${lost.join("\n")}`);
  }

  for (const path of removed) {
    rmSync(join(platform, path));
    removeEmptyParents(platform, path);
  }
  for (const [path, entry] of changed) {
    const absolute = join(platform, path);
    mkdirSync(dirname(absolute), { recursive: true });
    rmSync(absolute, { force: true });
    if (entry.symlink) {
      symlinkSync(entry.content.toString("utf8"), absolute);
    } else {
      writeFileSync(absolute, entry.content);
      chmodSync(absolute, entry.executable ? 0o755 : 0o644);
    }
  }
  return { written: changed.length, removed };
}
