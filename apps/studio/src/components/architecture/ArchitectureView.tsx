import { ArrowLeft, ExternalLink } from "lucide-react";
import { cn } from "@/lib/utils";
import type { Marks } from "../../architecture/architecture-marks";
import type { Difference } from "../../architecture/compare-architecture";
import { labelOf } from "../../architecture/labels";
import type { Architecture, Sentence } from "../../architecture/read-architecture";
import { contextKey, MODULE_KEY, moduleItemKey, type ModuleList } from "../../architecture/references";
import { Button } from "../ui/button";
import { ContextDetail } from "./ContextDetail";
import { ItemBadges, ItemNotes } from "./marks";
import { ModuleMap } from "./ModuleMap";

export interface ArchitectureViewProps {
  /** What is drawn: for a target compared with what is built, with what it removes. */
  architecture: Architecture;
  differences: ReadonlyMap<string, Difference>;
  marks: Marks;
  context: string | null;
  rule: string | null;
  onShow: (context: string | null, rule: string | null) => void;
  openModule: (location: string) => (() => void) | null;
  /** One line on how the file stands to the other of its pair. */
  standing?: string;
  /** Opens the target, from the file that has one beside it. */
  onOpenTarget?: () => void;
  /** Asks the agent to change one item. */
  onRequestChange?: (prompt: string) => void;
}

const DIFFERENCE_WORDS = { added: "added", changed: "changed", renamed: "renamed", removed: "removed" } as const;

export function differenceSummary(differences: ReadonlyMap<string, Difference>): string {
  const parts = (Object.keys(DIFFERENCE_WORDS) as Difference["state"][]).flatMap((state) => {
    const number = [...differences.values()].filter((difference) => difference.state === state).length;
    return number > 0 ? [`${number} ${DIFFERENCE_WORDS[state]}`] : [];
  });
  return parts.length > 0 ? parts.join(", ") : "Nothing differs from what is built";
}

function Entries({
  title,
  list,
  entries,
  differences,
  marks,
  openModule,
}: {
  title: string;
  list: ModuleList;
  entries: readonly Sentence[];
  differences: ReadonlyMap<string, Difference>;
  marks: Marks;
  openModule?: ArchitectureViewProps["openModule"];
}) {
  if (entries.length === 0) return null;
  return (
    <section aria-label={title} className="space-y-1.5">
      <h3 className="text-xs font-semibold tracking-wide text-muted-foreground uppercase">{title}</h3>
      <ul className="space-y-1.5">
        {entries.map((entry) => {
          const key = moduleItemKey(list, entry.name);
          const difference = differences.get(key);
          const held = marks.get(key);
          const open = openModule?.(entry.sentence);
          return (
            <li key={entry.name} className="text-xs">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className={cn("font-medium", difference?.state === "removed" && "line-through")}>
                  {labelOf(entry.name)}
                </span>
                {open && (
                  <Button variant="ghost" size="icon-xs" onClick={open} aria-label={`Open ${labelOf(entry.name)}`}>
                    <ExternalLink />
                  </Button>
                )}
                <ItemBadges difference={difference} marks={held} />
              </div>
              <p className="break-words text-muted-foreground">{entry.sentence}</p>
              <ItemNotes difference={difference} marks={held} />
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** A module's architecture: its parts and what stands around them, or one part in
 *  full. A module of one part opens inside it. */
export function ArchitectureView({
  architecture,
  differences,
  marks,
  context: chosen,
  rule,
  onShow,
  openModule,
  standing,
  onOpenTarget,
  onRequestChange,
}: ArchitectureViewProps) {
  const only = architecture.contexts.length === 1 ? architecture.contexts[0] : undefined;
  const context = only ?? architecture.contexts.find((entry) => entry.name === chosen);
  const shared = { differences, marks };
  const own = differences.get(MODULE_KEY);
  const contextDifference = context && differences.get(contextKey(context.name));
  const contextMarks = context && marks.get(contextKey(context.name));

  const around = (
    <>
      <Entries title="Who uses it" list="actors" entries={architecture.actors} {...shared} />
      <Entries title="Outside systems" list="externalSystems" entries={architecture.externalSystems} {...shared} />
      <Entries
        title="Other applications"
        list="applications"
        entries={architecture.applications}
        openModule={openModule}
        {...shared}
      />
    </>
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="shrink-0 space-y-1 border-b border-zinc-200 dark:border-zinc-800 px-4 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <h2 className="text-base font-semibold">{architecture.name ? labelOf(architecture.name) : "No name"}</h2>
          {architecture.type && (
            <span className="text-xs text-muted-foreground">
              {architecture.type === "library" ? "Shared library" : "Application"}
            </span>
          )}
          <ItemBadges difference={own} />
          {onOpenTarget && (
            <Button variant="outline" size="xs" className="ml-auto" onClick={onOpenTarget}>
              Show what is proposed
            </Button>
          )}
        </div>
        {architecture.description && <p className="max-w-3xl text-xs text-muted-foreground">{architecture.description}</p>}
        {standing && <p className="text-xs font-medium">{standing}</p>}
        <ItemNotes difference={own} unread={architecture.unread} />
      </header>

      {context ? (
        <>
          <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-zinc-200 dark:border-zinc-800 px-4 py-2">
            {!only && (
              <Button variant="ghost" size="xs" onClick={() => onShow(null, null)}>
                <ArrowLeft />
                All parts
              </Button>
            )}
            <h3 className="text-sm font-semibold">{labelOf(context.name)}</h3>
            <ItemBadges difference={contextDifference} marks={contextMarks} />
            {context.manifest && <code className="text-[11px] text-muted-foreground">{context.manifest}</code>}
            {context.description && <p className="w-full text-xs text-muted-foreground">{context.description}</p>}
            <ItemNotes difference={contextDifference} marks={contextMarks} />
          </div>
          <ContextDetail
            key={context.name}
            architecture={architecture}
            context={context}
            {...shared}
            selectedRule={rule}
            onSelectRule={(next) => onShow(context.name, next)}
            openModule={openModule}
            onRequestChange={onRequestChange}
          >
            {only && around}
          </ContextDetail>
        </>
      ) : architecture.contexts.length === 0 ? (
        <div className="p-4 text-xs text-muted-foreground">Nothing is described yet.</div>
      ) : (
        <div className="@container min-h-0 flex-1 overflow-y-auto">
          <div className="flex min-h-full flex-col @3xl:h-full @3xl:flex-row">
            <div className="relative h-96 min-w-0 shrink-0 @3xl:h-auto @3xl:flex-1">
              <ModuleMap
                architecture={architecture}
                {...shared}
                onOpenContext={(name) => onShow(name, null)}
                openModule={openModule}
              />
            </div>
            <aside className="space-y-4 border-t border-zinc-200 dark:border-zinc-800 p-4 @3xl:w-72 @3xl:overflow-y-auto @3xl:border-t-0 @3xl:border-l">
              {around}
            </aside>
          </div>
        </div>
      )}
    </div>
  );
}
