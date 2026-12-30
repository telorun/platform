import { readdirSync, readFileSync } from "node:fs";
import { LocalStorageAdapter } from "../loader/adapters/local-storage";
import { createWorkspaceChanges, ObservedWorkspaceAdapter } from "../loader/observed-workspace-adapter";

/** The example files of the format, shared with the authoring agent, whose tests
 *  check them. */
const EXAMPLES = `${__dirname}/../../../authoring-agent/chat/tests/__fixtures__/architecture`;

export const example = (path: string): string => readFileSync(`${EXAMPLES}/${path}`, "utf8");

/** Every file of the example workspace, by its path in it. */
export function exampleWorkspace(): Record<string, string> {
  return Object.fromEntries(
    readdirSync(`${EXAMPLES}/workspace`, { recursive: true, encoding: "utf8" })
      .filter((path) => path.endsWith(".yaml"))
      .map((path) => [path, example(`workspace/${path}`)]),
  );
}

/** A workspace at `/workspace` holding `files`, written over its adapter as any
 *  writer's are. */
export async function workspaceOf(files: Record<string, string>) {
  const changes = createWorkspaceChanges();
  const adapter = new ObservedWorkspaceAdapter(new LocalStorageAdapter("/workspace"), changes.publish);
  for (const [path, text] of Object.entries(files)) await adapter.writeFile(`/workspace/${path}`, text);
  return { adapter, changes };
}
