import { pathBasename } from "../loader/paths";

/** What a module is. */
export const ARCHITECTURE_FILE = "architecture.yaml";
/** Its target: the whole module as it is to become. */
export const ARCHITECTURE_TARGET_FILE = "architecture.desired.yaml";

export type ArchitectureFileRole = "current" | "target";

/** Which architecture file a path names, or null. Neither is a Telo manifest. */
export function architectureFileRole(path: string): ArchitectureFileRole | null {
  const name = pathBasename(path);
  if (name === ARCHITECTURE_FILE) return "current";
  return name === ARCHITECTURE_TARGET_FILE ? "target" : null;
}
