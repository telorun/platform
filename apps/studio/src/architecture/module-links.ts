import { isDirectoryReference } from "./architecture-marks";
import { labelOf } from "./labels";
import type { Architecture } from "./read-architecture";
import { contextKey, itemKey, moduleItemKey, resolveReference } from "./references";

/** What a module's contexts use and react to, within it and beyond it: the lines
 *  a map of the module draws. */

export interface LinkBox {
  id: string;
  /** A context of the module, a library or application of the workspace, a
   *  published library, or a system nobody here owns. */
  role: "context" | "library" | "published" | "application" | "external";
  name: string;
  /** Where it is, for another module of the workspace; its reference, for a published one. */
  location?: string;
  /** The key its differences and marks are kept by. */
  key: string;
}

export interface Link {
  from: string;
  to: string;
  uses: string[];
  reactsTo: string[];
}

export function moduleLinks(architecture: Architecture): { boxes: LinkBox[]; links: Link[] } {
  const boxes = new Map<string, LinkBox>();
  const links = new Map<string, Link>();
  const box = (entry: LinkBox) => {
    if (!boxes.has(entry.id)) boxes.set(entry.id, entry);
    return entry.id;
  };
  const link = (from: string, to: string) => {
    const id = `${from}>${to}`;
    const held = links.get(id) ?? { from, to, uses: [], reactsTo: [] };
    links.set(id, held);
    return held;
  };
  const note = (list: string[], name: string | undefined) => {
    if (name !== undefined && !list.includes(name)) list.push(name);
  };

  for (const context of architecture.contexts) {
    box({ id: contextKey(context.name), role: "context", name: context.name, key: contextKey(context.name) });
  }
  for (const system of architecture.externalSystems) {
    const key = moduleItemKey("externalSystems", system.name);
    box({ id: key, role: "external", name: system.name, key });
  }
  for (const application of architecture.applications) {
    const key = moduleItemKey("applications", application.name);
    box({ id: key, role: "application", name: application.name, location: application.sentence, key });
  }

  for (const context of architecture.contexts) {
    const from = contextKey(context.name);
    // One box per library, however many contexts import it and under whatever alias.
    const library = (alias: string) => {
      const reference = context.imports.find((entry) => entry.name === alias)!.sentence;
      return box({
        id: `library/${reference}`,
        role: isDirectoryReference(reference) ? "library" : "published",
        name: alias,
        location: reference,
        key: itemKey(context.name, "imports", alias),
      });
    };
    // A shared library of the workspace is drawn whatever names it.
    for (const entry of context.imports) {
      if (isDirectoryReference(entry.sentence)) link(from, library(entry.name));
    }
    const follow = (references: readonly string[], wanted: "used" | "events", member: "uses" | "reactsTo") => {
      for (const reference of references) {
        const target = resolveReference(architecture, context, reference, wanted);
        if (!target || target.kind === "builtin") continue;
        if (target.kind === "item") {
          if (target.context !== context.name) {
            note(link(from, contextKey(target.context))[member], labelOf(target.name));
          }
        } else if (target.kind === "external") {
          link(from, moduleItemKey("externalSystems", target.name));
        } else if (target.kind === "library") {
          note(link(from, library(target.alias))[member], labelOf(target.name));
        } else {
          note(link(from, moduleItemKey("applications", target.application))[member], labelOf(target.name));
        }
      }
    };
    for (const command of context.lists.commands) {
      follow(command.uses, "used", "uses");
      follow(command.reactsTo, "events", "reactsTo");
    }
    for (const query of context.lists.queries) follow(query.uses, "used", "uses");
    for (const screen of context.lists.screens) follow(screen.uses, "used", "uses");
  }

  return { boxes: [...boxes.values()], links: [...links.values()] };
}
