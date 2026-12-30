import { pathJoin } from "../loader/paths";
import { isDirectoryReference } from "./architecture-marks";
import { ARCHITECTURE_FILE, ARCHITECTURE_TARGET_FILE, architectureFileRole } from "./architecture-files";
import { moduleLinks, type Link } from "./module-links";
import { mayHoldModule } from "./module-paths";
import type { Architecture, ArchitectureRead } from "./read-architecture";

/**
 * The applications and shared libraries of a workspace, and what they use and
 * react to, joined from their architecture files. Paths are relative to the
 * workspace root, which is `""`.
 */

/** What the workspace knows of a module from its manifest. */
export interface ManifestModule {
  directory: string;
  name: string;
  type: "application" | "library";
  /** The directories of the workspace modules it imports, its own libraries followed. */
  imports: string[];
}

export interface WorkspaceModule {
  directory: string;
  name: string;
  type: "application" | "library";
  manifestPath?: string;
  currentPath?: string;
  targetPath?: string;
  /** Of the file that opens — the target, else `architecture.yaml`; null where
   *  there is neither, or it does not parse. */
  architecture: Architecture | null;
}

/** The file a module's row and box open. */
export const moduleFile = (module: WorkspaceModule): string =>
  module.targetPath ?? module.currentPath ?? module.manifestPath!;

export const isDescribed = (module: WorkspaceModule) => !!(module.targetPath ?? module.currentPath);

const join = (directory: string, name: string) => (directory === "" ? name : `${directory}/${name}`);

/** `location`, written in a file of `directory`, as a workspace directory. */
const directoryAt = (directory: string, location: string) => pathJoin("/", directory, location).slice(1);

/** The modules other than test suites and fixtures: each with a manifest, and
 *  each directory that holds a target and no module yet. */
export function workspaceModules(
  manifests: readonly ManifestModule[],
  reads: ReadonlyMap<string, ArchitectureRead>,
): WorkspaceModule[] {
  const known = new Map(manifests.filter((m) => mayHoldModule(m.directory)).map((m) => [m.directory, m]));
  const directories = new Set(known.keys());
  for (const path of reads.keys()) {
    if (architectureFileRole(path) !== "target") continue;
    const directory = path.slice(0, -ARCHITECTURE_TARGET_FILE.length).replace(/\/$/, "");
    if (mayHoldModule(directory)) directories.add(directory);
  }
  return [...directories].sort().map((directory) => {
    const manifest = known.get(directory);
    const targetPath = join(directory, ARCHITECTURE_TARGET_FILE);
    const currentPath = join(directory, ARCHITECTURE_FILE);
    const read = reads.get(targetPath) ?? reads.get(currentPath);
    const architecture = read?.ok ? read.architecture : null;
    return {
      directory,
      name: manifest?.name ?? architecture?.name ?? (directory || "Workspace"),
      type: manifest?.type ?? architecture?.type ?? "application",
      ...(manifest ? { manifestPath: join(directory, "telo.yaml") } : {}),
      ...(reads.has(currentPath) ? { currentPath } : {}),
      ...(reads.has(targetPath) ? { targetPath } : {}),
      architecture,
    };
  });
}

export interface WorkspaceBox {
  id: string;
  /** `absent`: a directory a file names that holds no module. */
  role: "application" | "library" | "external" | "absent";
  name: string;
  module?: WorkspaceModule;
}

export interface WorkspaceLink extends Link {
  /** A system the module lists and nothing of it uses: it stands beside it. */
  beside?: boolean;
}

export function workspaceLinks(
  modules: readonly WorkspaceModule[],
  manifests: readonly ManifestModule[],
): { boxes: WorkspaceBox[]; links: WorkspaceLink[] } {
  const boxes = new Map<string, WorkspaceBox>();
  const links = new Map<string, WorkspaceLink>();
  const moduleId = (directory: string) => `module/${directory}`;
  for (const module of modules) {
    boxes.set(moduleId(module.directory), {
      id: moduleId(module.directory),
      role: module.type,
      name: module.name,
      module,
    });
  }
  const at = (directory: string, name: string) => {
    const id = moduleId(directory);
    if (!boxes.has(id)) boxes.set(id, { id, role: "absent", name });
    return id;
  };
  const link = (from: string, to: string) => {
    const id = `${from}>${to}`;
    const held: WorkspaceLink = links.get(id) ?? { from, to, uses: [], reactsTo: [] };
    links.set(id, held);
    return held;
  };
  const add = (list: string[], names: readonly string[]) => {
    for (const name of names) if (!list.includes(name)) list.push(name);
  };

  for (const module of modules) {
    const from = moduleId(module.directory);
    const { architecture } = module;
    if (!architecture) {
      const imports = manifests.find((m) => m.directory === module.directory)?.imports ?? [];
      for (const directory of imports) {
        if (boxes.has(moduleId(directory)) && moduleId(directory) !== from) link(from, moduleId(directory));
      }
      continue;
    }
    const within = moduleLinks(architecture);
    const elsewhere = new Map<string, string>();
    for (const box of within.boxes) {
      if (box.role === "external") {
        const id = `external/${box.name}`;
        boxes.set(id, { id, role: "external", name: box.name });
        elsewhere.set(box.id, id);
      } else if ((box.role === "library" || box.role === "application") && box.location) {
        const directory = directoryAt(module.directory, box.location);
        if (directory !== module.directory) elsewhere.set(box.id, at(directory, box.name));
      }
    }
    for (const found of within.links) {
      const to = elsewhere.get(found.to);
      if (!to) continue;
      const held = link(from, to);
      add(held.uses, found.uses);
      add(held.reactsTo, found.reactsTo);
    }
    // What the file lists and no operation uses still stands with the module.
    for (const box of within.boxes) {
      const to = elsewhere.get(box.id);
      if (to && !links.has(`${from}>${to}`)) link(from, to).beside = box.role === "external";
    }
  }
  return { boxes: [...boxes.values()], links: [...links.values()] };
}

/** The names of the modules that use `module`. */
export function usersOf(
  module: WorkspaceModule,
  graph: { boxes: readonly WorkspaceBox[]; links: readonly WorkspaceLink[] },
): string[] {
  return graph.links
    .filter((link) => link.to === `module/${module.directory}`)
    .map((link) => graph.boxes.find((box) => box.id === link.from)!.name);
}

/** The module directories `manifestPath` imports, following through the files
 *  that are no module's manifest — a module's own libraries. */
export function importedDirectories(
  manifestPath: string,
  importGraph: ReadonlyMap<string, ReadonlySet<string>>,
  moduleDirectories: ReadonlyMap<string, string>,
): string[] {
  const seen = new Set([manifestPath]);
  const queue = [manifestPath];
  const found = new Set<string>();
  while (queue.length > 0) {
    for (const next of importGraph.get(queue.shift()!) ?? []) {
      if (seen.has(next)) continue;
      seen.add(next);
      const directory = moduleDirectories.get(next);
      if (directory === undefined) queue.push(next);
      else found.add(directory);
    }
  }
  return [...found];
}
