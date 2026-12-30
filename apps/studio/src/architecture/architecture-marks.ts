import { pathJoin } from "../loader/paths";
import { ARCHITECTURE_FILE, ARCHITECTURE_TARGET_FILE } from "./architecture-files";
import { labelOf, ruleTestPath } from "./labels";
import type { Architecture, ArchitectureContext } from "./read-architecture";
import { contextKey, itemKey, modelItems, moduleItemKey, resolveReference, type Wanted } from "./references";

/** What Studio computes of the workspace for an architecture file. */

export interface Mark {
  state: "Missing" | "Not tested" | "Not met";
  detail: string;
}

export type Marks = ReadonlyMap<string, readonly Mark[]>;

/** The files that make a directory a module's, the one to open first. */
export const MODULE_FILES = [ARCHITECTURE_TARGET_FILE, ARCHITECTURE_FILE, "telo.yaml"] as const;

/** Whether an `imports:` value names a directory rather than a published library. */
export const isDirectoryReference = (reference: string) => reference.startsWith(".");

/** A path the file names outside itself, and what naming it is. */
interface NamedPath {
  key: string;
  /** One file that has to be there, or for a module directory any of several. */
  files: string[];
  written: string;
  what: "file" | "module";
}

function namedPaths(architecture: Architecture, directory: string): NamedPath[] {
  const file = (key: string, written: string): NamedPath => ({
    key,
    files: [pathJoin(directory, written)],
    written,
    what: "file",
  });
  const module = (key: string, written: string): NamedPath => ({
    key,
    files: MODULE_FILES.map((name) => pathJoin(directory, written, name)),
    written,
    what: "module",
  });
  return [
    ...architecture.applications.map((entry) => module(moduleItemKey("applications", entry.name), entry.sentence)),
    ...architecture.contexts.flatMap((context) => [
      ...(context.manifest ? [file(contextKey(context.name), context.manifest)] : []),
      ...context.imports
        .filter((entry) => isDirectoryReference(entry.sentence))
        .map((entry) => module(itemKey(context.name, "imports", entry.name), entry.sentence)),
      ...context.lists.rules.flatMap((rule) =>
        rule.tests.map((test) => file(itemKey(context.name, "rules", rule.name), test)),
      ),
    ]),
  ];
}

/** Every file whose existence the marks of `architecture`, in `directory`, ask about. */
export function filesToLookFor(architecture: Architecture, directory: string): string[] {
  return [
    ...new Set([
      ...namedPaths(architecture, directory).flatMap((path) => path.files),
      ...architecture.contexts.flatMap((context) =>
        context.lists.rules.map((rule) => pathJoin(directory, ruleTestPath(context.name, rule.name))),
      ),
    ]),
  ];
}

/** Each name of a context that has to resolve inside the file. */
function references(context: ArchitectureContext): { key: string; name: string; wanted: Wanted }[] {
  const out: { key: string; name: string; wanted: Wanted }[] = [];
  const push = (key: string, written: readonly string[], wanted: Wanted) => {
    for (const name of written) out.push({ key, name, wanted });
  };
  const { lists } = context;
  for (const list of ["commands", "queries", "screens"] as const) {
    for (const item of lists[list]) {
      const key = itemKey(context.name, list, item.name);
      push(key, item.uses, list === "screens" ? "operations" : "used");
      push(key, [...item.reactsTo, ...item.publishes], "events");
      push(key, item.changes.map((change) => change.item), "changed");
    }
  }
  const shaped = [
    ...modelItems(context),
    ...(["events", "kinds"] as const).flatMap((list) =>
      lists[list].map((item) => ({ item, key: itemKey(context.name, list, item.name) })),
    ),
  ];
  for (const { item, key } of shaped) push(key, item.fields.flatMap((field) => field.references ?? []), "models");
  for (const store of lists.stores) {
    const key = itemKey(context.name, "stores", store.name);
    push(key, store.keeps, "models");
    push(key, store.kind ? [store.kind] : [], "kinds");
  }
  for (const kind of lists.kinds) {
    push(itemKey(context.name, "kinds", kind.name), kind.extends ? [kind.extends] : [], "kinds");
  }
  for (const rule of lists.rules) push(itemKey(context.name, "rules", rule.name), rule.appliesTo, "applicable");
  return out;
}

const WANTED_NOUNS: Record<Wanted, string> = {
  operations: "action or question",
  used: "action, question or outside system",
  events: "announcement",
  models: "thing",
  changed: "thing that can change",
  kinds: "kind",
  applicable: "action, question or kind",
};

export interface MarkInput {
  architecture: Architecture;
  /** The directory the file lies in. */
  directory: string;
  /** For a target, the `architecture.yaml` beside it, or null where there is none:
   *  what a target names need not exist yet, so only what that file names too
   *  is marked as absent from the workspace, and only a rule it holds too as
   *  untested. Undefined for `architecture.yaml`. */
  built?: Architecture | null;
  /** The files of `filesToLookFor` that exist; null while they are looked for. */
  files: ReadonlySet<string> | null;
}

export function architectureMarks({ architecture, directory, built, files }: MarkInput): Marks {
  const marks = new Map<string, Mark[]>();
  const mark = (key: string, state: Mark["state"], detail: string) => {
    const held = marks.get(key) ?? [];
    if (!held.some((entry) => entry.state === state && entry.detail === detail)) held.push({ state, detail });
    marks.set(key, held);
  };

  const builtNames =
    built === undefined
      ? null
      : new Set((built ? namedPaths(built, directory) : []).flatMap((path) => path.files));
  // Null for `architecture.yaml`, whose every rule is one to test.
  const builtRules =
    built === undefined
      ? null
      : new Set(
          (built?.contexts ?? []).flatMap((context) =>
            context.lists.rules.map((rule) => itemKey(context.name, "rules", rule.name)),
          ),
        );
  if (files) {
    for (const path of namedPaths(architecture, directory)) {
      if (path.files.some((file) => files.has(file))) continue;
      if (builtNames && !path.files.some((file) => builtNames.has(file))) continue;
      mark(
        path.key,
        "Missing",
        path.what === "file" ? `There is no file ${path.written}.` : `There is no module in ${path.written}.`,
      );
    }
  }

  for (const context of architecture.contexts) {
    for (const { key, name, wanted } of references(context)) {
      if (!resolveReference(architecture, context, name, wanted)) {
        mark(key, "Missing", `There is no ${WANTED_NOUNS[wanted]} “${name}”.`);
      }
    }
    for (const list of ["commands", "queries", "screens"] as const) {
      for (const item of context.lists[list]) {
        for (const actor of item.actors) {
          if (!architecture.actors.some((entry) => entry.name === actor)) {
            mark(itemKey(context.name, list, item.name), "Missing", `Nobody called “${actor}” is listed.`);
          }
        }
      }
    }
    for (const command of context.lists.commands) {
      for (const change of command.changes) {
        const changed = resolveReference(architecture, context, change.item, "changed");
        if (changed?.kind !== "item") continue;
        for (const state of [...change.from, ...change.to]) {
          if (!changed.item.states.includes(state)) {
            mark(
              itemKey(context.name, "commands", command.name),
              "Missing",
              `${labelOf(changed.item.name)} has no state “${state}”.`,
            );
          }
        }
      }
    }
    for (const rule of context.lists.rules) {
      const key = itemKey(context.name, "rules", rule.name);
      if (rule.notMet) mark(key, "Not met", rule.notMet);
      if (!files || (builtRules && !builtRules.has(key))) continue;
      const tests = [ruleTestPath(context.name, rule.name), ...rule.tests];
      if (!tests.some((test) => files.has(pathJoin(directory, test)))) {
        mark(key, "Not tested", `No test file: ${tests.join(", ")}.`);
      }
    }
  }
  return marks;
}
