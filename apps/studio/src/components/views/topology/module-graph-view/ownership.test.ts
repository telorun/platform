// Where a write made on a card lands, by the site the graph says its
// declaration is written at.
import type { GraphEdge, GraphNode, GraphRow, ModuleGraph } from "@telorun/analyzer";
import { describe, expect, it } from "vitest";
import { edgeClearWrites } from "./edge-delete";

/** An application whose one boot entry holds a declaration, its call written
 *  as `dispatch` says, with the declaration naming `store`. */
function booting(ownerSite: string, dispatch: GraphRow["dispatch"], row: Partial<GraphRow> = {}): ModuleGraph {
  const port = { slot: "targets[]", refs: ["Acme.Service"], roles: [], array: true, class: "flow", slots: [], acceptsInline: true };
  const root = {
    id: "app",
    kind: "Telo.Application",
    name: "app",
    ownership: "named",
    root: true,
    ports: [port],
    rows: [{ id: "app#target:0", kind: "target", path: "targets[0]", array: "targets", index: 0, depth: 0, dispatch, ...row }],
    rowArrays: [{ field: "targets", kind: "target" }],
  } as unknown as GraphNode;
  const card = { id: "card", kind: "Acme.Job", name: "", ownership: "inline", owner: "app", ownerSite, ports: [], rows: [], rowArrays: [] } as unknown as GraphNode;
  const edge = { id: "card->store", from: "card", to: "store", toName: "store", class: "flow", use: ["call"], slot: "store", path: "store" } as unknown as GraphEdge;
  return {
    root,
    nodes: [root, card],
    edges: [edge],
    regions: [],
    kinds: [],
    nodeById: (id: string) => [root, card].find((node) => node.id === id),
    edgesFrom: (id: string) => (id === "card" ? [edge] : []),
    edgesTo: () => [],
  } as unknown as ModuleGraph;
}

const writtenPaths = (graph: ModuleGraph) =>
  edgeClearWrites(graph, ["card->store"], () => true).map((write) => write.concretePath);

describe("a write made on a card", () => {
  it("lands at the row's alternative site where the declaration is written there", () => {
    const graph = booting(
      "targets[0].invoke",
      {
        path: "targets[0]",
        refs: ["Acme.Service"],
        acceptsInline: true,
        alternatives: [{ path: "targets[0].invoke", refs: ["Acme.Job"], acceptsInline: true }],
      },
      // Named by what the call's arguments read, not by what it calls.
      { target: "site", targetNode: "site" },
    );
    expect(writtenPaths(graph)).toEqual(["targets[0].invoke.store"]);
  });

  it("lands at the row's own site where that holds the declaration", () => {
    const graph = booting(
      "targets[0]",
      {
        path: "targets[0]",
        refs: ["Acme.Service"],
        inline: true,
        acceptsInline: true,
        alternatives: [{ path: "targets[0].invoke", refs: ["Acme.Job"], acceptsInline: true }],
      },
      { targetNode: "card" },
    );
    expect(writtenPaths(graph)).toEqual(["targets[0].store"]);
  });
});
