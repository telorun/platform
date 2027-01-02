import { joinConcretePath } from "../../../../lib/concrete-path";
import type { GraphNode, GraphRow, ModuleGraph } from "@telorun/analyzer";

/**
 * Children each box draws inside itself, in declaration order.
 *
 * An OWNED declaration — one written inline at a slot, or inside a `with:`
 * scope — belongs inside its owner's box because the manifest says so: it
 * exists nowhere but that owner's YAML. Nothing else nests: a box drawn inside
 * another is a claim the manifest has to make.
 *
 * `withoutCards` leaves out the declarations a canvas draws as cards in their
 * slots (see {@link dockOf}): those are placed by the box's own geometry, not
 * as laid-out children.
 */
export function ownershipIndex(graph: ModuleGraph, withoutCards = false): Map<string, GraphNode[]> {
  const owned = new Map<string, GraphNode[]>();
  for (const node of graph.nodes) {
    if (node.ownership !== "inline" && node.ownership !== "scoped") continue;
    if (!node.owner) continue;
    if (withoutCards && dockOf(graph, node)) continue;
    owned.set(node.owner, [...(owned.get(node.owner) ?? []), node]);
  }
  return owned;
}

/** Where a declaration written at a slot is docked on its owner: the row whose
 *  dispatch holds it, or the port slot that does. */
export interface Dock {
  owner: GraphNode;
  /** Concrete path of the site on the owner. */
  path: string;
  row?: GraphRow;
}

const atSites = new WeakMap<ModuleGraph, ModuleGraph>();

/**
 * The graph with each row's call at the site its declaration is written at.
 *
 * A row's `dispatch` names its primary site and lists the other spellings of
 * the same call as `alternatives` — a boot target's `targets[0]` and
 * `targets[0].invoke`. A declaration written at an alternative (its
 * `ownerSite`) makes that the row's call, holding it: `inline`, the declaration
 * as `targetNode`, and no `target`, since a name the row took from what the
 * call's arguments read is not what it calls. A model from an older engine is
 * returned as it is. Applying it twice changes nothing.
 */
export function declaredAtSites(graph: ModuleGraph): ModuleGraph {
  const known = atSites.get(graph);
  if (known) return known;
  const declared = new Map<string, string>();
  for (const node of graph.nodes) {
    if (node.ownership === "inline" && node.owner) declared.set(`${node.owner}\0${node.ownerSite}`, node.id);
  }
  const moved = new Map<string, GraphNode>();
  if (drawsSlots(graph)) {
    for (const node of graph.root ? [graph.root, ...graph.nodes] : graph.nodes) {
      let changed = false;
      const rows = node.rows.map((row): GraphRow => {
        if (!row.dispatch?.alternatives) return row;
        const { alternatives, inline: _primary, ...primary } = row.dispatch;
        const site = alternatives.find((alt) => declared.has(`${node.id}\0${alt.path}`));
        if (!site) return row;
        changed = true;
        const { target: _read, ...rest } = row;
        return {
          ...rest,
          targetNode: declared.get(`${node.id}\0${site.path}`)!,
          dispatch: { ...site, inline: true, alternatives: [primary, ...alternatives.filter((alt) => alt !== site)] },
        };
      });
      if (changed) moved.set(node.id, { ...node, rows });
    }
  }
  const at = (node: GraphNode): GraphNode => moved.get(node.id) ?? node;
  const result: ModuleGraph = moved.size
    ? {
        ...graph,
        ...(graph.root ? { root: at(graph.root) } : {}),
        nodes: graph.nodes.map(at),
        nodeById: (id) => moved.get(id) ?? graph.nodeById(id),
      }
    : graph;
  atSites.set(graph, result);
  atSites.set(result, result);
  return result;
}

/**
 * The slot holding this declaration, read off the owner's own docking marks
 * (`dispatch.inline` / a slot's `inline`, naming it as `targetNode`).
 *
 * A declaration the loader extracted into a document of its own is named by a
 * reference instead, so it has no dock and stays a box.
 */
export function dockOf(graph: ModuleGraph, node: GraphNode): Dock | undefined {
  if (node.ownership !== "inline" || !node.owner) return undefined;
  const owner = declaredAtSites(graph).nodeById(node.owner);
  if (!owner) return undefined;
  const row = owner.rows.find((r) => r.dispatch?.inline && r.targetNode === node.id);
  if (row) return { owner, path: row.dispatch!.path, row };
  for (const port of owner.ports) {
    const slot = port.slots.find((s) => s.inline && s.targetNode === node.id);
    if (slot) return { owner, path: slot.path };
  }
  return undefined;
}

/**
 * The named box a card belongs to, and the path from it to the card — where a
 * write made on the card lands, since a card has no document of its own.
 * A node that is no card is its own host.
 */
export function hostOf(graph: ModuleGraph, node: GraphNode): { host: GraphNode; prefix: string } {
  let current = node;
  let prefix = "";
  const seen = new Set<string>();
  for (let dock = dockOf(graph, current); dock && !seen.has(current.id); dock = dockOf(graph, current)) {
    seen.add(current.id);
    prefix = joinConcretePath(dock.path, prefix);
    current = dock.owner;
  }
  return { host: current, prefix };
}

/** A path on a card, as a path on its host. */
export const hostPath = (prefix: string, path: string): string => joinConcretePath(prefix, path);

/**
 * Does this graph say where a declaration may be written?
 *
 * An engine that does carries `acceptsInline` on every port and dispatch and
 * emits no `inline` row; the canvas then draws every slot, and each
 * declaration as a card in it. A model from an older engine is drawn as it
 * always was.
 */
export function drawsSlots(graph: ModuleGraph): boolean {
  let answered = false;
  for (const node of graph.nodes) {
    for (const port of node.ports) {
      if (port.acceptsInline === undefined) return false;
      answered = true;
    }
    for (const row of node.rows) {
      if (row.kind === "inline") return false;
      if (!row.dispatch) continue;
      if (row.dispatch.acceptsInline === undefined) return false;
      answered = true;
    }
  }
  return answered;
}
