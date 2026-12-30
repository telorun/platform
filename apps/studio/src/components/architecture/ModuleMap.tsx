import { AppWindow, Globe, Library, Package } from "lucide-react";
import { useMemo } from "react";
import type { Mark, Marks } from "../../architecture/architecture-marks";
import type { Difference } from "../../architecture/compare-architecture";
import { labelOf } from "../../architecture/labels";
import { moduleLinks } from "../../architecture/module-links";
import type { Architecture, ArchitectureContext } from "../../architecture/read-architecture";
import { LinkCanvas, type CanvasBox } from "./LinkCanvas";
import { DIFFERENCE_STATES, type State } from "./marks";

const ROLE_ICONS = { library: Library, published: Package, application: AppWindow, external: Globe } as const;

const ROLE_WORDS = {
  library: "Shared library",
  published: "Published library",
  application: "Other application",
  external: "Outside system",
} as const;

const count = (number: number, one: string, many: string) => `${number} ${number === 1 ? one : many}`;

function summaryOf(context: ArchitectureContext): string {
  const { rules, commands, queries, screens } = context.lists;
  return [
    count(rules.length, "rule", "rules"),
    ...(commands.length + queries.length > 0
      ? [count(commands.length + queries.length, "operation", "operations")]
      : []),
    ...(screens.length > 0 ? [count(screens.length, "screen", "screens")] : []),
  ].join(" · ");
}

export interface ModuleMapProps {
  architecture: Architecture;
  differences: ReadonlyMap<string, Difference>;
  marks: Marks;
  onOpenContext: (context: string) => void;
  /** Opens another module's box, or answers null where there is none to open. */
  openModule: (location: string) => (() => void) | null;
}

/** The module's parts, what they use and react to, and what stands around them. */
export function ModuleMap({ architecture, differences, marks, onOpenContext, openModule }: ModuleMapProps) {
  const { boxes, links } = useMemo(() => moduleLinks(architecture), [architecture]);

  const drawn: CanvasBox[] = boxes.map((box) => {
    const context = box.role === "context" ? architecture.contexts.find((entry) => entry.name === box.name) : undefined;
    // A part's box sums what is inside it; any other stands for one entry.
    const inside = context
      ? [box.key, ...[...marks.keys(), ...differences.keys()].filter((key) => key.startsWith(`${box.key}/`))]
      : [box.key];
    const tally = new Map<Mark["state"], number>();
    for (const key of new Set(inside)) {
      for (const mark of marks.get(key) ?? []) tally.set(mark.state, (tally.get(mark.state) ?? 0) + 1);
    }
    const own = differences.get(box.key)?.state;
    const difference = own ?? (context && inside.some((key) => differences.has(key)) ? "changed" : undefined);
    const badges: [State, number][] = [
      ...(difference ? [[DIFFERENCE_STATES[difference], 1] as [State, number]] : []),
      ...tally,
    ];
    return {
      id: box.id,
      name: box.role === "published" ? box.name : labelOf(box.name),
      icon: box.role === "context" ? undefined : ROLE_ICONS[box.role],
      lines: context
        ? [
            ...(context.description ? [{ text: context.description, clamp: true }] : []),
            { text: summaryOf(context) },
          ]
        : [{ text: ROLE_WORDS[box.role as keyof typeof ROLE_WORDS] }],
      solid: box.role === "context",
      large: !!context,
      struck: own === "removed",
      badges,
      onOpen: context
        ? () => onOpenContext(context.name)
        : box.location && box.role !== "published"
          ? (openModule(box.location) ?? undefined)
          : undefined,
    };
  });

  return <LinkCanvas boxes={drawn} links={links} label="Map of the module" />;
}
