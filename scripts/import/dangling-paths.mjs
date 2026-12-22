// A relative path an imported file names must reach something in platform. One
// that reaches nothing here but something in telo was left pointing at what did
// not move, and fails the import; one that reaches neither is not a reference.
//
// A literal is read from the file's own directory and from its package or crate
// root, where tests run. Paths assembled at run time are left to the tests.

import { posix } from "node:path";

import { ImportError } from "./import-error.mjs";
import { DIRECTORIES, OWNED_DIRECTORIES, OWNED_FILES } from "./imported-layout.mjs";
import { git } from "./source-checkout.mjs";

/** telo directory the source is mounted at in platform. */
const MOUNT = "telo";

/** `../…`, `./../…` or `/../…` (appended to a directory variable), not continuing a longer path segment. */
const LITERAL = /(?<![\w.\-])(?:\.?\/)?(?:\.\.\/)+[\w@.\-/+]*/g;

/** Markdown links have their own check. Container build files are not checked; an edit to one is a
 *  rewrite rule, or the next import overwrites it. */
const SKIPPED = /\.mdx?$|(^|\/)(Dockerfile(\.[^/]*)?|[^/]*\.Dockerfile|[^/]*\.dockerignore|\.dockerignore)$/;

/** An extensionless (or `.js`-spelled) module specifier names one of these. */
const MODULE_SOURCES = /\.(ts|tsx|mts|cts|js|jsx|mjs|cjs)$/;
const EXTENSIONS = [".ts", ".tsx", ".d.ts", ".mts", ".js", ".mjs", ".json"];

function candidates(file, target) {
  if (!MODULE_SOURCES.test(file)) return [target];
  const spelled = target.match(/^(.*)\.([mc]?)jsx?$/);
  return [
    target,
    ...EXTENSIONS.map((extension) => `${target}${extension}`),
    ...(spelled ? [`${spelled[1]}.${spelled[2]}ts`, `${spelled[1]}.tsx`] : []),
  ];
}

/** Build output is untracked everywhere: what decides is the directory it is built in. */
const outsideBuildOutput = (target) =>
  target.replace(/(^|\/)(dist|node_modules|target)(\/.*)?$/, "") || ".";

function withDirectories(files) {
  const held = new Set(["."]);
  for (const file of files) {
    for (let path = file; path !== "."; path = posix.dirname(path)) held.add(path);
  }
  return held;
}

/** Platform's hand-written files: everything its git holds that the import does not own. */
function handWritten(platform) {
  return git(platform, ["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
    .split("\0")
    .filter(
      (path) =>
        path !== "" &&
        !OWNED_FILES.includes(path) &&
        !OWNED_DIRECTORIES.some((directory) => path.startsWith(`${directory}/`)),
    );
}

export function assertNoDanglingPaths(platform, source, tree) {
  const held = withDirectories([...tree.keys(), ...handWritten(platform)]);
  const packageRoots = new Set(
    [...tree.keys()]
      .filter((path) => /(^|\/)(package\.json|Cargo\.toml)$/.test(path))
      .map((path) => posix.dirname(path)),
  );
  const packageRoot = (file) => {
    let directory = posix.dirname(file);
    while (directory !== "." && !packageRoots.has(directory)) directory = posix.dirname(directory);
    return directory;
  };
  const inPlatform = (path) =>
    held.has(path) ||
    path === MOUNT ||
    (path.startsWith(`${MOUNT}/`) && source.kind(path.slice(MOUNT.length + 1)) !== undefined);
  const inTelo = (path) => source.kind(path) !== undefined;
  // telo's copy of a moved directory resolves at the pin and is gone after it.
  const movedInMount = (path) =>
    DIRECTORIES.some((directory) => `${path}/`.startsWith(`${MOUNT}/${directory}/`));

  const dangling = [];
  for (const [file, entry] of tree) {
    if (SKIPPED.test(file) || entry.content.includes(0)) continue;
    const bases = new Set([posix.dirname(file), packageRoot(file)]);
    const refused = new Set();
    for (const [match] of entry.content.toString("utf8").matchAll(LITERAL)) {
      // A full stop after a path belongs to the sentence.
      const literal = match.replace(/(?<=[^./])\.+$/, "");
      // Bare parents (`../..`) are the start of a path assembled at run time.
      if (literal.split("/").every((segment) => ["", ".", ".."].includes(segment))) continue;
      const targets = [...bases]
        .map((base) => posix.join(base, literal).replace(/\/$/, ""))
        .filter((target) => target !== ".." && !target.startsWith("../"))
        .flatMap((target) => candidates(file, target));
      const reaches = (has) =>
        targets.some((target) => has(target) || has(outsideBuildOutput(target)));
      if (targets.some(movedInMount) || (!reaches(inPlatform) && reaches(inTelo))) {
        refused.add(literal);
      }
    }
    for (const literal of refused) dangling.push(`  ${file} (from telo's '${entry.source}'): ${literal}`);
  }
  if (dangling.length > 0) {
    throw new ImportError(
      "Imported files name paths that reach nothing in platform but exist in telo, or telo's copy " +
        `of a moved directory. Add a rule to scripts/import/rewrite-rules.mjs:\n${dangling.join("\n")}`,
    );
  }
}
