import type { Architecture, ArchitectureContext, ArchitectureItem, ListName } from "./read-architecture";

/**
 * Where the things of an architecture are, and what a name written in one leads
 * to. A key names a thing across the two files of a module: the comparison and
 * the marks are kept by it.
 */

export const MODULE_KEY = "module";

export type ModuleList = "actors" | "externalSystems" | "applications";

export const contextKey = (context: string) => `contexts/${context}`;
export const itemKey = (context: string, list: ListName | "imports", name: string) =>
  `contexts/${context}/${list}/${name}`;
export const innerKey = (context: string, aggregate: string, name: string) =>
  `${itemKey(context, "aggregates", aggregate)}/entities/${name}`;
export const moduleItemKey = (list: ModuleList, name: string) => `${list}/${name}`;

/** What a name has to lead to, by the member that writes it. */
export type Wanted = "operations" | "used" | "events" | "models" | "changed" | "kinds" | "applicable";

export interface ModelEntry {
  item: ArchitectureItem;
  list: "aggregates" | "entities" | "valueObjects";
  /** The aggregate an inner entity lives in. */
  inside?: string;
  key: string;
}

/** Every model item of a context, those inside its aggregates included. */
export function modelItems(context: ArchitectureContext): ModelEntry[] {
  const top = (list: ModelEntry["list"]): ModelEntry[] =>
    context.lists[list].map((item) => ({ item, list, key: itemKey(context.name, list, item.name) }));
  return [
    ...top("aggregates"),
    ...context.lists.aggregates.flatMap((aggregate) =>
      aggregate.entities.map(
        (item): ModelEntry => ({
          item,
          list: "entities",
          inside: aggregate.name,
          key: innerKey(context.name, aggregate.name, item.name),
        }),
      ),
    ),
    ...top("entities"),
    ...top("valueObjects"),
  ];
}

export type Target =
  | { kind: "item"; context: string; name: string; key: string; item: ArchitectureItem }
  | { kind: "external"; name: string }
  /** A name of an imported library, which this file does not hold. */
  | { kind: "library"; alias: string; name: string }
  | { kind: "application"; application: string; context: string; name: string }
  | { kind: "builtin"; name: string };

const LISTS: Record<Exclude<Wanted, "models" | "changed">, readonly ListName[]> = {
  operations: ["commands", "queries"],
  used: ["commands", "queries"],
  events: ["events"],
  kinds: ["kinds"],
  applicable: ["commands", "queries", "kinds"],
};

function inContext(context: ArchitectureContext, name: string, wanted: Wanted): Target | null {
  const found = (item: ArchitectureItem, key: string): Target => ({
    kind: "item",
    context: context.name,
    name,
    key,
    item,
  });
  if (wanted === "models" || wanted === "changed") {
    const entry = modelItems(context).find(
      (model) => model.item.name === name && (wanted === "models" || model.list !== "valueObjects"),
    );
    return entry ? found(entry.item, entry.key) : null;
  }
  for (const list of LISTS[wanted]) {
    const item = context.lists[list].find((entry) => entry.name === name);
    if (item) return found(item, itemKey(context.name, list, name));
  }
  return null;
}

/** What `reference`, written in `context`, leads to; null where it leads nowhere. */
export function resolveReference(
  architecture: Architecture,
  context: ArchitectureContext,
  reference: string,
  wanted: Wanted,
): Target | null {
  const parts = reference.split(".");
  if (parts.length === 1) {
    const own = inContext(context, reference, wanted);
    if (own) return own;
    return wanted === "used" && architecture.externalSystems.some((system) => system.name === reference)
      ? { kind: "external", name: reference }
      : null;
  }
  // What applies a rule stands in the rule's own context.
  if (wanted === "applicable") return null;
  const name = parts[parts.length - 1];
  if (parts.length === 3) {
    const [application, inner] = parts;
    const known = architecture.applications.some((entry) => entry.name === application);
    // Another application can only be used.
    return known && (wanted === "operations" || wanted === "used" || wanted === "models")
      ? { kind: "application", application, context: inner, name }
      : null;
  }
  if (parts.length !== 2) return null;
  const [first] = parts;
  if (wanted === "kinds" && first === "Telo") return { kind: "builtin", name: reference };
  if (wanted === "kinds" && first === "Self") return inContext(context, name, wanted);
  const other = architecture.contexts.find((entry) => entry.name === first);
  if (other) return inContext(other, name, wanted);
  return context.imports.some((entry) => entry.name === first) ? { kind: "library", alias: first, name } : null;
}
