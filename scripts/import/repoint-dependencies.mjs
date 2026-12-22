// What an imported program takes from telo as code, written for where telo now is:
// npm dependencies become `link:` into `telo/`, and Cargo path dependencies and
// `include_str!` / `include_bytes!` literals that reach a file the import does not
// hold are sent under `telo/`. Read from the files themselves, so a dependency
// telo gains needs no rule.

import { posix } from "node:path";

import { ImportError } from "./import-error.mjs";

/** telo directory the source is mounted at in platform. */
const MOUNT = "telo";

/** name -> the telo directories holding a package of that name. */
function teloPackages(source) {
  const packages = new Map();
  for (const path of source.trackedMatching(/(^|\/)package\.json$/)) {
    if (/(^|\/)(__fixtures__|node_modules)\//.test(path)) continue;
    const { name } = JSON.parse(source.text(path));
    if (name !== undefined) packages.set(name, [...(packages.get(name) ?? []), posix.dirname(path)]);
  }
  return packages;
}

function linkPackages(source, tree, path, entry) {
  let packages;
  const text = entry.content.toString("utf8");
  const linked = text.replace(/"([^"\n]+)"(\s*:\s*)"workspace:[^"\n]*"/g, (_, name, colon) => {
    packages ??= teloPackages(source);
    const found = packages.get(name) ?? [];
    if (found.length !== 1) {
      throw new ImportError(
        `'${path}' depends on '${name}' by workspace, and telo holds ${found.length} packages of that name.`,
      );
    }
    if (tree.has(`${found[0]}/package.json`)) {
      throw new ImportError(`'${path}' depends on '${name}', which is imported too: platform's workspaces do not list it.`);
    }
    return `"${name}"${colon}"link:${posix.relative(posix.dirname(path), `${MOUNT}/${found[0]}`)}"`;
  });
  entry.content = Buffer.from(linked);
}

/** `reference`, resolved from the imported file `path`, written for telo's mount
 *  when the import holds nothing there. */
function mounted(source, tree, path, reference, isDirectory) {
  const target = posix.join(posix.dirname(tree.get(path).source), reference);
  const marker = isDirectory ? posix.join(target, "Cargo.toml") : target;
  if (tree.has(marker)) return reference;
  if (target.startsWith("..") || source.kind(marker) !== "file") {
    throw new ImportError(`'${path}' names '${reference}', which neither the import nor telo holds.`);
  }
  return posix.relative(posix.dirname(path), `${MOUNT}/${target}`);
}

export function repointDependencies(source, tree) {
  for (const [path, file] of tree) {
    if (file.symlink) continue;
    const name = posix.basename(path);
    if (name === "package.json") {
      linkPackages(source, tree, path, file);
    } else if (name === "Cargo.toml") {
      const text = file.content.toString("utf8");
      const repointed = text.replace(
        /(\bpath\s*=\s*")(\.\.\/[^"\n]+)(")/g,
        (_, open, reference, close) => `${open}${mounted(source, tree, path, reference, true)}${close}`,
      );
      file.content = Buffer.from(repointed);
    } else if (name.endsWith(".rs")) {
      const text = file.content.toString("utf8");
      const repointed = text.replace(
        /(\binclude_(?:str|bytes)!\(\s*")(\.\.\/[^"\n]+)(")/g,
        (_, open, reference, close) => `${open}${mounted(source, tree, path, reference, false)}${close}`,
      );
      if (repointed !== text) file.content = Buffer.from(repointed);
    }
  }
}
