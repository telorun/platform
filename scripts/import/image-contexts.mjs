// The build contexts of the images built from platform's root, written for where telo now is. A
// `Dockerfile.dockerignore` admits paths of one repository; here those the import does not hold are
// under `telo/`, and a telo crate no program reaches is not admitted at all, since platform's Cargo
// workspace does not read it.

import { posix } from "node:path";

import { ImportError } from "./import-error.mjs";

/** telo directory the source is mounted at in platform. */
const MOUNT = "telo";

const CONTEXTS = [
  "apps/agent/Dockerfile.dockerignore",
  "apps/control-plane/Dockerfile.dockerignore",
  "apps/studio/Dockerfile.dockerignore",
];

/** `path = "…"` of a Cargo manifest, resolved from the manifest's directory. */
const dependencyPaths = (text, directory) =>
  [...text.matchAll(/\bpath\s*=\s*"(\.[^"\n]*)"/g)].map((match) => posix.join(directory, match[1]));

/** The telo crate directories the imported programs depend on, directly or through one another. */
function reachedCrates(source, tree) {
  const pending = [];
  for (const [path, entry] of tree) {
    if (posix.basename(path) !== "Cargo.toml") continue;
    for (const target of dependencyPaths(entry.content.toString("utf8"), posix.dirname(path))) {
      if (target.startsWith(`${MOUNT}/`)) pending.push(target.slice(MOUNT.length + 1));
    }
  }
  const reached = new Set();
  while (pending.length > 0) {
    const directory = pending.pop();
    const manifest = posix.join(directory, "Cargo.toml");
    if (reached.has(directory) || source.kind(manifest) !== "file") continue;
    reached.add(directory);
    pending.push(...dependencyPaths(source.text(manifest), directory));
  }
  return reached;
}

/** The directory of the telo crate `path` is part of, if it is part of one. */
function crateOf(source, path) {
  for (let directory = path; directory !== "."; directory = posix.dirname(directory)) {
    if (source.kind(posix.join(directory, "Cargo.toml")) === "file") return directory;
  }
  return undefined;
}

export function repointImageContexts(source, tree) {
  const crates = reachedCrates(source, tree);
  const held = [...tree.keys()];
  const imported = (path) => held.some((file) => file === path || file.startsWith(`${path}/`));

  const repoint = (line) => {
    // Comments, and patterns that match at any depth or everything.
    if (line === "" || line.startsWith("#") || line.includes("*")) return [line];
    const admitted = line.startsWith("!");
    const path = admitted ? line.slice(1) : line;
    if (imported(path)) return [line];
    const mounted = `${admitted ? "!" : ""}${MOUNT}/${path}`;
    if (!path.includes("/")) {
      // A root file both repositories hold: the Cargo workspace is platform's alone, while a
      // Node build installs telo's workspace and then platform's.
      if (source.kind(path) !== "file") {
        throw new ImportError(`A build context admits '${path}', which neither the import nor telo holds.`);
      }
      return path.startsWith("Cargo.") ? [line] : [line, mounted];
    }
    const crate = crateOf(source, path);
    return crate !== undefined && !crates.has(crate) ? [] : [mounted];
  };

  for (const file of CONTEXTS) {
    const entry = tree.get(file);
    if (!entry) throw new ImportError(`The import holds no build context at '${file}'.`);
    entry.content = Buffer.from(
      entry.content.toString("utf8").split("\n").flatMap(repoint).join("\n"),
    );
  }
}
