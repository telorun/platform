// The telo checkout the import reads. It must be clean, so that what is imported
// is what the commit it is attributed to holds.

import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync, readlinkSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { posix } from "node:path";

import { ImportError } from "./import-error.mjs";

export function git(cwd, args, options = {}) {
  try {
    return execFileSync("git", ["-C", cwd, ...args], {
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["pipe", "pipe", "pipe"],
      ...options,
    });
  } catch (err) {
    throw new ImportError(
      `'git ${args.join(" ")}' failed in '${cwd}': ${String(err.stderr || err.message).trim()}`,
    );
  }
}

export function openSourceCheckout(from) {
  let root;
  let toplevel;
  try {
    root = realpathSync(from);
    toplevel = realpathSync(git(root, ["rev-parse", "--show-toplevel"]).trim());
  } catch (err) {
    throw new ImportError(
      `'${from}' is not a git checkout (${err.message}). Pass the root of a telo checkout with ` +
        "--from, or run 'git submodule update --init' for the default 'telo/'.",
    );
  }
  if (toplevel !== root) {
    throw new ImportError(
      `'${from}' is not the root of a git checkout (it lies inside '${toplevel}'). Pass the root ` +
        "of a telo checkout with --from, or run 'git submodule update --init' for the default 'telo/'.",
    );
  }
  const commit = git(root, ["rev-parse", "HEAD"]).trim();
  const changes = git(root, [
    "status",
    "--porcelain",
    "--untracked-files=all",
    "--ignore-submodules=none",
  ]).trimEnd();
  if (changes !== "") {
    throw new ImportError(
      `The source checkout '${root}' has uncommitted changes, so what would be imported is not ` +
        `what ${commit} holds. Commit or discard them, then run again:\n${changes}`,
    );
  }

  /** path -> git file mode */
  const tracked = new Map();
  const directories = new Set();
  for (const record of git(root, ["ls-files", "-s", "-z"]).split("\0")) {
    if (record === "") continue;
    const tab = record.indexOf("\t");
    const path = record.slice(tab + 1);
    tracked.set(path, record.slice(0, record.indexOf(" ")));
    for (let dir = posix.dirname(path); dir !== "."; dir = posix.dirname(dir)) directories.add(dir);
  }

  const requireTracked = (path) => {
    if (!tracked.has(path)) {
      throw new ImportError(`'${path}' is not tracked in the source checkout at ${commit}.`);
    }
  };

  return {
    root,
    commit,
    /** 'file', 'directory' or undefined. */
    kind(path) {
      if (tracked.has(path)) return "file";
      return directories.has(path) ? "directory" : undefined;
    },
    /** Tracked files under a directory, which must hold at least one. */
    filesUnder(directory) {
      const files = [...tracked.keys()].filter((path) => path.startsWith(`${directory}/`)).sort();
      if (files.length === 0) {
        throw new ImportError(`The source holds no tracked file under '${directory}/'.`);
      }
      return files;
    },
    trackedMatching(pattern) {
      return [...tracked.keys()].filter((path) => pattern.test(path)).sort();
    },
    /** A tracked entry as it stands in the working tree. */
    entry(path) {
      requireTracked(path);
      const mode = tracked.get(path);
      const absolute = join(root, path);
      if (mode === "120000") {
        return { symlink: true, executable: false, content: Buffer.from(readlinkSync(absolute)) };
      }
      if (mode !== "100644" && mode !== "100755") {
        throw new ImportError(`'${path}' has git mode ${mode}; only files and symlinks are copied.`);
      }
      if (!lstatSync(absolute, { throwIfNoEntry: false })) {
        throw new ImportError(`'${path}' is tracked but missing from the source's working tree (a sparse checkout?).`);
      }
      return { symlink: false, executable: mode === "100755", content: readFileSync(absolute) };
    },
    text(path) {
      requireTracked(path);
      return readFileSync(join(root, path), "utf8");
    },
  };
}
