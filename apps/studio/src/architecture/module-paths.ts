/**
 * Which directories may hold a module. Paths are relative to the workspace root,
 * which is `""`. The authoring agent follows the same rule, proven against one list
 * of paths (`apps/authoring-agent/chat/tests/__fixtures__/architecture/module-paths.json`).
 */

const NEVER_A_MODULE: ReadonlySet<string> = new Set(["tests", "__fixtures__"]);

/** Whether a directory may hold a module: not a test suite or a fixture, nor
 *  anything beneath one, and not the probes at the workspace root. */
export function mayHoldModule(directory: string): boolean {
  const parts = directory.split("/");
  return parts[0] !== ".probes" && !parts.some((part) => NEVER_A_MODULE.has(part));
}
