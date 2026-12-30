import { sameManifestValue } from "../lib/manifest-value-equality";
import { isRecord } from "../lib/utils";
import {
  LIST_NAMES,
  type Architecture,
  type ArchitectureContext,
  type ArchitectureItem,
  type ListName,
  type Sentence,
} from "./read-architecture";
import { contextKey, innerKey, itemKey, MODULE_KEY, moduleItemKey, type ModuleList } from "./references";

/** A target against the `architecture.yaml` beside it: by context, list and
 *  name, or through `renamedFrom` while the old name is still there. */

export interface Difference {
  state: "added" | "removed" | "changed" | "renamed";
  /** The members that differ. */
  members: string[];
  /** The old name of a renamed thing. */
  from?: string;
}

export interface Comparison {
  differences: ReadonlyMap<string, Difference>;
  /** The target with what it removes put back, so it can be drawn. */
  merged: Architecture;
}

type Category = "operations" | "events" | "models" | "kinds";

/** Per context, old name to new name. */
type Renames = Map<string, Record<Category, Map<string, string>>>;

const CATEGORY_LISTS: Record<Category, readonly ListName[]> = {
  operations: ["commands", "queries"],
  events: ["events"],
  models: ["aggregates", "entities", "valueObjects"],
  kinds: ["kinds"],
};

interface Named {
  name: string;
  renamedFrom?: string;
}

interface Matched<T> {
  pairs: { next: T; previous: T }[];
  added: T[];
  removed: T[];
}

function match<T extends Named>(next: readonly T[], previous: readonly T[]): Matched<T> {
  const left = new Map(previous.map((item) => [item.name, item]));
  const found = new Map<T, T>();
  const claim = (item: T, name: string | undefined) => {
    const old = name === undefined ? undefined : left.get(name);
    if (!old || found.has(item)) return;
    found.set(item, old);
    left.delete(old.name);
  };
  const held = new Map(previous.map((item) => [item.name, item]));
  // Written in both files: a rename that was built already.
  const spent = (item: T) => held.get(item.name)?.renamedFrom === item.renamedFrom;
  // A rename claims its old name before another item can take it by name.
  for (const item of next) if (!spent(item)) claim(item, item.renamedFrom);
  for (const item of next) claim(item, item.name);
  return {
    pairs: next.filter((item) => found.has(item)).map((item) => ({ next: item, previous: found.get(item)! })),
    added: next.filter((item) => !found.has(item)),
    removed: [...left.values()],
  };
}

function renamesOf(target: Architecture, current: Architecture): Renames {
  const renames: Renames = new Map();
  for (const context of target.contexts) {
    const old = current.contexts.find((entry) => entry.name === context.name);
    const own: Record<Category, Map<string, string>> = {
      operations: new Map(),
      events: new Map(),
      models: new Map(),
      kinds: new Map(),
    };
    renames.set(context.name, own);
    if (!old) continue;
    const all = (from: ArchitectureContext, category: Category) =>
      CATEGORY_LISTS[category].flatMap((list) => [
        ...from.lists[list],
        ...from.lists[list].flatMap((item) => item.entities),
      ]);
    for (const category of Object.keys(CATEGORY_LISTS) as Category[]) {
      for (const pair of match(all(context, category), all(old, category)).pairs) {
        if (pair.next.name !== pair.previous.name) own[category].set(pair.previous.name, pair.next.name);
      }
    }
  }
  return renames;
}

/** An old reference written in `context`, in the target's names. */
function renamed(renames: Renames, context: string, reference: string, categories: readonly Category[]): string {
  const parts = reference.split(".");
  if (parts.length > 2) return reference;
  const own = renames.get(parts.length === 2 ? parts[0] : context);
  const name = parts[parts.length - 1];
  for (const category of categories) {
    const next = own?.[category].get(name);
    if (next !== undefined) return [...parts.slice(0, -1), next].join(".");
  }
  return reference;
}

const REFERENCE_MEMBERS: Readonly<Record<string, readonly Category[]>> = {
  appliesTo: ["operations", "kinds"],
  uses: ["operations"],
  reactsTo: ["events"],
  publishes: ["events"],
  keeps: ["models"],
  extends: ["kinds"],
  kind: ["kinds"],
};

/** An old member's value as the target's names would write it. */
function inNewNames(renames: Renames, context: string, member: string, value: unknown): unknown {
  const rename = (reference: unknown, categories: readonly Category[]) =>
    typeof reference === "string" ? renamed(renames, context, reference, categories) : reference;
  const categories = REFERENCE_MEMBERS[member];
  if (categories) {
    return Array.isArray(value) ? value.map((entry) => rename(entry, categories)) : rename(value, categories);
  }
  if (!isRecord(value)) return value;
  const map = (entry: (key: string, value: unknown) => [string, unknown]) =>
    Object.fromEntries(Object.entries(value).map(([key, written]) => entry(key, written)));
  if (member === "changes") return map((key, moves) => [renamed(renames, context, key, ["models"]), moves]);
  if (member === "fields") {
    return map((key, written) => [
      key,
      Array.isArray(written) ? written.map((entry) => rename(entry, ["models"])) : rename(written, ["models"]),
    ]);
  }
  if (member === "entities") {
    return map((key, entity) => [
      renamed(renames, context, key, ["models"]),
      isRecord(entity)
        ? Object.fromEntries(
            Object.entries(entity).map(([inner, written]) => [inner, inNewNames(renames, context, inner, written)]),
          )
        : entity,
    ]);
  }
  return value;
}

function withoutRenames(member: string, value: unknown): unknown {
  if (member !== "entities" || !isRecord(value)) return value;
  return Object.fromEntries(
    Object.entries(value).map(([name, entity]) => [
      name,
      isRecord(entity) ? { ...entity, renamedFrom: undefined } : entity,
    ]),
  );
}

function changedMembers(
  next: Record<string, unknown>,
  previous: Record<string, unknown>,
  translate: (member: string, value: unknown) => unknown = (_member, value) => value,
  skip: ReadonlySet<string> = new Set(["renamedFrom"]),
): string[] {
  return [...new Set([...Object.keys(next), ...Object.keys(previous)])].filter(
    (member) =>
      !skip.has(member) &&
      !sameManifestValue(
        withoutRenames(member, next[member]),
        withoutRenames(member, translate(member, previous[member])),
      ),
  );
}

const CONTEXT_OWN: ReadonlySet<string> = new Set(["renamedFrom", "imports", ...LIST_NAMES]);
const FILE_OWN: ReadonlySet<string> = new Set(["actors", "externalSystems", "applications", "contexts"]);

export function compareArchitectures(target: Architecture, current: Architecture): Comparison {
  const differences = new Map<string, Difference>();
  const renames = renamesOf(target, current);
  const add = (key: string, difference: Difference) => differences.set(key, difference);

  const sentencesOf = (next: Sentence[], previous: Sentence[], key: (name: string) => string): Sentence[] => {
    const matched = match<Sentence>(next, previous);
    for (const item of matched.added) add(key(item.name), { state: "added", members: [] });
    for (const item of matched.removed) add(key(item.name), { state: "removed", members: [] });
    for (const pair of matched.pairs) {
      if (pair.next.sentence !== pair.previous.sentence) add(key(pair.next.name), { state: "changed", members: [] });
    }
    return [...next, ...matched.removed];
  };

  const itemsOf = (
    context: string,
    next: ArchitectureItem[],
    previous: ArchitectureItem[],
    key: (name: string) => string,
  ): ArchitectureItem[] => {
    const matched = match(next, previous);
    for (const item of matched.added) add(key(item.name), { state: "added", members: [] });
    for (const item of matched.removed) add(key(item.name), { state: "removed", members: [] });
    const inner = new Map<ArchitectureItem, ArchitectureItem>();
    for (const pair of matched.pairs) {
      const members = changedMembers(pair.next.members, pair.previous.members, (member, value) =>
        inNewNames(renames, context, member, value),
      );
      if (pair.next.name !== pair.previous.name) {
        add(key(pair.next.name), { state: "renamed", members, from: pair.previous.name });
      } else if (members.length > 0) {
        add(key(pair.next.name), { state: "changed", members });
      }
      if (pair.next.entities.length > 0 || pair.previous.entities.length > 0) {
        const entities = itemsOf(context, pair.next.entities, pair.previous.entities, (name) =>
          innerKey(context, pair.next.name, name),
        );
        inner.set(pair.next, { ...pair.next, entities });
      }
    }
    return [...next.map((item) => inner.get(item) ?? item), ...matched.removed];
  };

  const contexts = match<ArchitectureContext>(target.contexts, current.contexts);
  for (const context of contexts.added) add(contextKey(context.name), { state: "added", members: [] });
  for (const context of contexts.removed) add(contextKey(context.name), { state: "removed", members: [] });
  const merged = new Map<ArchitectureContext, ArchitectureContext>();
  for (const { next, previous } of contexts.pairs) {
    const members = changedMembers(next.members, previous.members, undefined, CONTEXT_OWN);
    if (members.length > 0) add(contextKey(next.name), { state: "changed", members });
    merged.set(next, {
      ...next,
      imports: sentencesOf(next.imports, previous.imports, (name) => itemKey(next.name, "imports", name)),
      lists: Object.fromEntries(
        LIST_NAMES.map((list) => [
          list,
          itemsOf(next.name, next.lists[list], previous.lists[list], (name) => itemKey(next.name, list, name)),
        ]),
      ) as Record<ListName, ArchitectureItem[]>,
    });
  }

  const ofModule = (list: ModuleList) =>
    sentencesOf(target[list], current[list], (name) => moduleItemKey(list, name));
  const own = changedMembers(target.members, current.members, undefined, FILE_OWN);
  if (own.length > 0) add(MODULE_KEY, { state: "changed", members: own });

  return {
    differences,
    merged: {
      ...target,
      actors: ofModule("actors"),
      externalSystems: ofModule("externalSystems"),
      applications: ofModule("applications"),
      contexts: [...target.contexts.map((context) => merged.get(context) ?? context), ...contexts.removed],
    },
  };
}
