import { graphlib, layout } from "@dagrejs/dagre";
import {
  BaseEdge,
  Controls,
  EdgeLabelRenderer,
  getBezierPath,
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  type Edge,
  type EdgeProps,
  type Node,
  type NodeProps,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import type { LucideIcon } from "lucide-react";
import { useMemo } from "react";
import { cn } from "@/lib/utils";
import type { Link } from "../../architecture/module-links";
import { useColorMode } from "../../theme/color-mode";
import { StateBadge, type State } from "./marks";

/** A map of boxes and what each uses and reacts to. */

export interface CanvasBox {
  id: string;
  name: string;
  icon?: LucideIcon;
  /** What kind of thing stands outside, or what is inside. */
  lines: { text: string; clamp?: boolean }[];
  /** A part of the module drawn, rather than something around it. */
  solid: boolean;
  large?: boolean;
  struck?: boolean;
  badges: [State, number][];
  onOpen?: () => void;
}

export interface CanvasLink extends Link {
  /** Stands with its source, which neither uses it nor reacts to it. */
  beside?: boolean;
}

interface BoxData extends Record<string, unknown> {
  box: CanvasBox;
  /** What it uses and reacts to, as the lines say it. */
  connections: string[];
}

const SIZES = { large: { width: 264, height: 148 }, small: { width: 220, height: 84 } };

const sizeOf = (box: CanvasBox) => (box.large ? SIZES.large : SIZES.small);

function BoxNode({ data }: NodeProps<Node<BoxData>>) {
  const { box, connections } = data;
  const { icon: Icon, onOpen } = box;
  const body = (
    <>
      <span className="flex items-center gap-1.5">
        {Icon && <Icon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />}
        <span className={cn("truncate text-sm font-semibold", box.struck && "line-through")}>{box.name}</span>
      </span>
      {box.lines.map((line) => (
        <span
          key={line.text}
          className={cn(line.clamp ? "line-clamp-2 text-xs" : "truncate text-[11px]", "text-muted-foreground")}
        >
          {line.text}
        </span>
      ))}
      <span className="flex flex-wrap gap-1">
        {box.badges.map(([state, number]) => (
          <StateBadge key={state} state={state} count={number} />
        ))}
      </span>
      {connections.length > 0 && <span className="sr-only">{connections.join(". ")}</span>}
    </>
  );
  const shape = cn(
    "nopan flex size-full flex-col gap-1 overflow-hidden rounded-lg border bg-card px-3 py-2 text-left text-card-foreground shadow-sm",
    box.solid ? "border-zinc-300 dark:border-zinc-700" : "border-dashed border-zinc-400 dark:border-zinc-600",
  );
  return (
    <>
      <Handle type="target" position={Position.Left} className="!opacity-0" isConnectable={false} />
      {onOpen ? (
        <button
          type="button"
          onClick={onOpen}
          className={cn(shape, "cursor-pointer hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring")}
        >
          {body}
        </button>
      ) : (
        <div className={shape}>{body}</div>
      )}
      <Handle type="source" position={Position.Right} className="!opacity-0" isConnectable={false} />
    </>
  );
}

/** A line with its words beneath one another, so they fit between two boxes. */
function LinkEdge({ id, data, style, markerEnd, ...ends }: EdgeProps<Edge<{ words: string[] }>>) {
  const [path, x, y] = getBezierPath(ends);
  return (
    <>
      <BaseEdge id={id} path={path} style={style} markerEnd={markerEnd} />
      <EdgeLabelRenderer>
        <div
          className="pointer-events-none absolute max-w-44 rounded bg-background/90 px-1 text-center text-[10px] text-muted-foreground"
          style={{ transform: `translate(-50%, -50%) translate(${x}px, ${y}px)` }}
        >
          {data?.words.map((words) => (
            <div key={words}>{words}</div>
          ))}
        </div>
      </EdgeLabelRenderer>
    </>
  );
}

const NODE_TYPES = { box: BoxNode };
const EDGE_TYPES = { link: LinkEdge };

const listed = (names: string[]) => {
  const shown = names.filter(Boolean);
  return shown.length > 2 ? `${shown.slice(0, 2).join(", ")} +${shown.length - 2}` : shown.join(", ");
};

function linkWords(link: CanvasLink): string[] {
  if (link.beside) return [];
  return [
    ...(link.uses.length > 0 || link.reactsTo.length === 0 ? [`uses ${listed(link.uses)}`.trim()] : []),
    ...(link.reactsTo.length > 0 ? [`reacts to ${listed(link.reactsTo)}`] : []),
  ];
}

function placed(boxes: readonly CanvasBox[], links: readonly CanvasLink[]): Map<string, { x: number; y: number }> {
  const graph = new graphlib.Graph();
  graph.setGraph({ rankdir: "LR", nodesep: 32, ranksep: 200 });
  graph.setDefaultEdgeLabel(() => ({}));
  for (const box of boxes) graph.setNode(box.id, { ...sizeOf(box) });
  for (const link of links) graph.setEdge(link.from, link.to);
  layout(graph);
  return new Map(
    boxes.map((box) => {
      const node = graph.node(box.id) as { x: number; y: number; width: number; height: number };
      return [box.id, { x: node.x - node.width / 2, y: node.y - node.height / 2 }];
    }),
  );
}

export function LinkCanvas({
  boxes,
  links,
  label,
}: {
  boxes: readonly CanvasBox[];
  links: readonly CanvasLink[];
  label: string;
}) {
  const colorMode = useColorMode();
  const shape = JSON.stringify([boxes.map((box) => [box.id, box.large]), links.map((link) => [link.from, link.to])]);
  // Placed by what stands and what joins it, not by what the boxes say.
  const positions = useMemo(() => placed(boxes, links), [shape]); // eslint-disable-line react-hooks/exhaustive-deps

  const nameOf = (id: string) => boxes.find((box) => box.id === id)!.name;

  const nodes: Node<BoxData>[] = boxes.map((box) => ({
    id: box.id,
    type: "box",
    position: positions.get(box.id)!,
    ...sizeOf(box),
    draggable: false,
    selectable: false,
    focusable: false,
    // The canvas turns the pointer off a node that is neither dragged nor selected.
    style: { pointerEvents: "all" },
    data: {
      box,
      connections: links
        .filter((link) => link.from === box.id)
        .map((link) =>
          link.beside
            ? `${nameOf(link.to)} stands beside it`
            : `${linkWords(link).join(" and ")} from ${nameOf(link.to)}`,
        ),
    },
  }));

  const edges: Edge[] = links.map((link) => ({
    id: `${link.from}>${link.to}`,
    source: link.from,
    target: link.to,
    type: "link",
    data: { words: linkWords(link) },
    focusable: false,
    selectable: false,
    ...(link.beside ? {} : { markerEnd: { type: MarkerType.ArrowClosed } }),
    // Dashed where nothing is asked, only reacted to; the label says it too.
    style: link.uses.length === 0 && link.reactsTo.length > 0 ? { strokeDasharray: "6 4" } : undefined,
  }));

  return (
    <ReactFlow
      // Remounted when what is drawn changes, so the view is fitted to it again.
      key={boxes.map((box) => box.id).join("|")}
      nodes={nodes}
      edges={edges}
      nodeTypes={NODE_TYPES}
      edgeTypes={EDGE_TYPES}
      colorMode={colorMode}
      fitView
      fitViewOptions={{ maxZoom: 1, minZoom: 0.5, padding: 0.15 }}
      minZoom={0.25}
      nodesConnectable={false}
      edgesFocusable={false}
      zoomOnDoubleClick={false}
      proOptions={{ hideAttribution: true }}
      aria-label={label}
    >
      <Controls showInteractive={false} />
    </ReactFlow>
  );
}
