import { ExternalLink, MessageSquarePlus, Target as TargetIcon } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";
import { cn } from "@/lib/utils";
import { changeItemPrompt, changeRulePrompt } from "../../agent/prepared-prompts";
import { isDirectoryReference, type Marks } from "../../architecture/architecture-marks";
import type { Difference } from "../../architecture/compare-architecture";
import { labelOf } from "../../architecture/labels";
import type { Architecture, ArchitectureContext, ArchitectureItem, Field } from "../../architecture/read-architecture";
import { itemKey, modelItems, resolveReference, type ModelEntry } from "../../architecture/references";
import { Button } from "../ui/button";
import { ItemBadges, ItemNotes } from "./marks";

/** `Rooms.getRoom` reads "Get room · Rooms". */
export function referenceLabel(reference: string): string {
  const parts = reference.split(".");
  const name = labelOf(parts[parts.length - 1]);
  return parts.length === 1 ? name : `${name} · ${parts.slice(0, -1).map(labelOf).join(" › ")}`;
}

const referenceList = (references: readonly string[]) => references.map(referenceLabel).join(", ");

const stateList = (states: readonly string[]) => states.map(labelOf).join(" or ");

export interface ContextDetailProps {
  architecture: Architecture;
  context: ArchitectureContext;
  differences: ReadonlyMap<string, Difference>;
  marks: Marks;
  selectedRule: string | null;
  onSelectRule: (rule: string | null) => void;
  openModule: (location: string) => (() => void) | null;
  /** What the module says of itself, where this is its only part. */
  children?: ReactNode;
  /** Asks the agent to change one item. */
  onRequestChange?: (prompt: string) => void;
}

interface Drawn {
  item: ArchitectureItem;
  itemKey: string;
  differences: ReadonlyMap<string, Difference>;
  marks: Marks;
  applies?: boolean;
  /** Puts the request to change it into the composer. */
  ask?: () => void;
}

function RequestChange({ name, ask }: { name: string; ask?: () => void }) {
  if (!ask) return null;
  return (
    <Button
      variant="ghost"
      size="icon-xs"
      className="ml-auto"
      onClick={ask}
      aria-label={`Request changes to ${name}`}
      data-tooltip="Request changes"
    >
      <MessageSquarePlus />
    </Button>
  );
}

/** One thing of the file: its name, what is marked on it, and what it says. */
function Card({
  item,
  itemKey: key,
  differences,
  marks,
  applies,
  ask,
  hint,
  children,
}: Drawn & { hint?: string; children?: ReactNode }) {
  const difference = differences.get(key);
  const held = marks.get(key);
  const removed = difference?.state === "removed";
  return (
    <li
      data-applies={applies || undefined}
      className={cn(
        "space-y-1 rounded-md border border-zinc-200 dark:border-zinc-800 bg-card px-3 py-2 text-card-foreground",
        removed && "border-dashed opacity-70",
        applies && "border-brand ring-2 ring-brand dark:border-brand",
      )}
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <h4 className={cn("text-sm font-medium", removed && "line-through")}>{labelOf(item.name)}</h4>
        {hint && <span className="text-[11px] text-muted-foreground">{hint}</span>}
        {applies && (
          <span className="inline-flex items-center gap-1 rounded bg-brand px-1.5 py-px text-[10px] font-medium text-background">
            <TargetIcon className="size-3" aria-hidden />
            The rule applies here
          </span>
        )}
        <ItemBadges difference={difference} marks={held} />
        <RequestChange name={labelOf(item.name)} ask={removed ? undefined : ask} />
      </div>
      {item.description && <p className="text-xs text-muted-foreground">{item.description}</p>}
      {children}
      <ItemNotes difference={difference} marks={held} unread={item.unread} />
    </li>
  );
}

function Facts({ facts }: { facts: readonly (readonly [string, ReactNode])[] }) {
  const shown = facts.filter(([, value]) => value !== undefined && value !== "");
  if (shown.length === 0) return null;
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 text-xs">
      {shown.map(([name, value]) => (
        <div key={name} className="col-span-2 grid grid-cols-subgrid">
          <dt className="text-muted-foreground">{name}</dt>
          <dd className="min-w-0 break-words">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

const fieldText = (field: Field) =>
  field.references
    ? `${field.many ? "Several of " : ""}${referenceList(field.references)}`
    : (field.sentence ?? "");

const fieldFacts = (fields: readonly Field[]) => fields.map((field) => [labelOf(field.name), fieldText(field)] as const);

function Section({ title, empty, children }: { title: string; empty?: boolean; children: ReactNode }) {
  if (empty) return null;
  return (
    <section aria-label={title} className="space-y-2">
      <h3 className="text-xs font-semibold tracking-wide text-muted-foreground uppercase">{title}</h3>
      <ul className="space-y-2">{children}</ul>
    </section>
  );
}

/** What an item of each list is called in a request to change it. */
const NOUNS: Record<keyof ArchitectureContext["lists"], string> = {
  aggregates: "thing",
  entities: "thing",
  valueObjects: "thing",
  commands: "action",
  queries: "question",
  events: "announcement",
  stores: "store",
  screens: "screen",
  kinds: "kind",
  rules: "rule",
};

const THING_HINTS = { aggregates: "Changes as one", entities: "Record", valueObjects: "Value" } as const;

/** How commands move a thing between its states. */
function movesOf(architecture: Architecture, key: string): string[] {
  return architecture.contexts.flatMap((context) =>
    context.lists.commands.flatMap((command) =>
      command.changes
        .filter((change) => {
          const target = resolveReference(architecture, context, change.item, "changed");
          return target?.kind === "item" && target.key === key && change.from.length + change.to.length > 0;
        })
        .map((change) => {
          const action = labelOf(command.name);
          if (change.from.length === 0) return `${action}: starts as ${stateList(change.to)}`;
          if (change.to.length === 0) return `${action}: only while ${stateList(change.from)}`;
          return `${action}: ${stateList(change.from)} → ${stateList(change.to)}`;
        }),
    ),
  );
}

function Thing({ entry, ...drawn }: Omit<Drawn, "item" | "itemKey"> & { entry: ModelEntry; architecture: Architecture }) {
  const { item, key, list, inside } = entry;
  const moves = item.states.length > 0 ? movesOf(drawn.architecture, key) : [];
  return (
    <Card {...drawn} item={item} itemKey={key} hint={inside ? `Part of ${labelOf(inside)}` : THING_HINTS[list]}>
      <Facts facts={fieldFacts(item.fields)} />
      {item.states.length > 0 && (
        <div className="space-y-1 text-xs">
          <ul aria-label={`States of ${labelOf(item.name)}`} className="flex flex-wrap gap-1">
            {item.states.map((state) => (
              <li key={state} className="rounded-full border border-zinc-200 dark:border-zinc-800 px-2 py-px">
                {labelOf(state)}
              </li>
            ))}
          </ul>
          <ul aria-label={`Moves of ${labelOf(item.name)}`} className="text-muted-foreground">
            {moves.map((move) => (
              <li key={move}>{move}</li>
            ))}
          </ul>
        </div>
      )}
      <Facts facts={[["Not called", item.avoid.join(", ")]]} />
    </Card>
  );
}

function Rule({
  selected,
  onSelect,
  ask,
  ...drawn
}: Drawn & { selected: boolean; onSelect: () => void }) {
  const { item, differences, marks } = drawn;
  const difference = differences.get(drawn.itemKey);
  const held = marks.get(drawn.itemKey);
  const removed = difference?.state === "removed";
  return (
    <li
      className={cn(
        "space-y-1 rounded-md border border-zinc-200 dark:border-zinc-800 bg-card px-3 py-2 text-card-foreground",
        selected && "border-brand ring-2 ring-brand dark:border-brand",
        removed && "border-dashed opacity-70",
      )}
    >
      <button
        type="button"
        aria-pressed={selected}
        onClick={onSelect}
        className="block w-full space-y-0.5 rounded text-left focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className={cn("block text-sm font-medium", removed && "line-through")}>{labelOf(item.name)}</span>
        <span className="block text-xs">{item.statement}</span>
      </button>
      <div className="flex flex-wrap items-center gap-1.5">
        <ItemBadges difference={difference} marks={held} />
        {item.examples.length > 0 && !selected && (
          <span className="text-[11px] text-muted-foreground">
            {item.examples.length === 1 ? "1 example" : `${item.examples.length} examples`}
          </span>
        )}
        <RequestChange name={labelOf(item.name)} ask={removed ? undefined : ask} />
      </div>
      {selected && (
        <>
          <Facts
            facts={[
              ["Otherwise", item.otherwise],
              ["Applies to", referenceList(item.appliesTo)],
              ["Tests", item.tests.join(", ")],
            ]}
          />
          {item.examples.length > 0 && (
            <div className="text-xs">
              <p className="text-muted-foreground">Examples</p>
              <Facts facts={item.examples.map((example) => [labelOf(example.name), example.sentence] as const)} />
            </div>
          )}
        </>
      )}
      {/* Which file a rule's test is looked for in is detail; the badge says there is none. */}
      <ItemNotes
        difference={difference}
        marks={selected ? held : held?.filter((mark) => mark.state !== "Not tested")}
        unread={item.unread}
      />
    </li>
  );
}

export function ContextDetail({
  architecture,
  context,
  differences,
  marks,
  selectedRule,
  onSelectRule,
  openModule,
  children,
  onRequestChange,
}: ContextDetailProps) {
  const { lists } = context;
  const rule = lists.rules.find((entry) => entry.name === selectedRule);
  const applied = new Set(
    (rule?.appliesTo ?? []).flatMap((name) => {
      const target = resolveReference(architecture, context, name, "applicable");
      return target?.kind === "item" ? [target.key] : [];
    }),
  );
  const things = modelItems(context);

  const column = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (selectedRule) column.current?.querySelector("[data-applies]")?.scrollIntoView({ block: "nearest" });
  }, [selectedRule]);

  const asking = (noun: string, name: string) =>
    onRequestChange && (() => onRequestChange(changeItemPrompt(noun, labelOf(name), labelOf(context.name))));
  const drawn = (list: keyof typeof lists, item: ArchitectureItem): Drawn => {
    const key = itemKey(context.name, list, item.name);
    return { item, itemKey: key, differences, marks, applies: applied.has(key), ask: asking(NOUNS[list], item.name) };
  };

  return (
    <div className="@container min-h-0 flex-1 overflow-y-auto @3xl:overflow-hidden">
      <div className="grid gap-4 p-4 @3xl:h-full @3xl:grid-cols-[minmax(0,5fr)_minmax(0,6fr)]">
        <div className="@3xl:min-h-0 @3xl:overflow-y-auto">
          <section aria-label="Rules" className="space-y-2">
            <h3 className="text-xs font-semibold tracking-wide text-muted-foreground uppercase">Rules</h3>
            {lists.rules.length === 0 && <p className="text-xs text-muted-foreground">No rules: nothing has to hold.</p>}
            <ul className="space-y-2">
              {lists.rules.map((item) => (
                <Rule
                  key={item.name}
                  {...drawn("rules", item)}
                  ask={
                    onRequestChange &&
                    (() => onRequestChange(changeRulePrompt(item.statement ?? labelOf(item.name))))
                  }
                  selected={item.name === selectedRule}
                  onSelect={() => onSelectRule(item.name === selectedRule ? null : item.name)}
                />
              ))}
            </ul>
          </section>
        </div>
        <div ref={column} className="space-y-5 @3xl:min-h-0 @3xl:overflow-y-auto">
          <Section title="What it deals with" empty={things.length === 0}>
            {things.map((entry) => (
              <Thing
                key={entry.key}
                entry={entry}
                architecture={architecture}
                differences={differences}
                marks={marks}
                ask={asking("thing", entry.item.name)}
              />
            ))}
          </Section>
          <Section title="What can be done" empty={lists.commands.length === 0}>
            {lists.commands.map((item) => (
              <Card key={item.name} {...drawn("commands", item)}>
                <Facts
                  facts={[
                    ["Who", referenceList(item.actors)],
                    ["After", referenceList(item.reactsTo)],
                    ["Runs", item.schedule],
                    ["Changes", referenceList(item.changes.map((change) => change.item))],
                    ["Announces", referenceList(item.publishes)],
                    ["Uses", referenceList(item.uses)],
                  ]}
                />
              </Card>
            ))}
          </Section>
          <Section title="What can be asked" empty={lists.queries.length === 0}>
            {lists.queries.map((item) => (
              <Card key={item.name} {...drawn("queries", item)}>
                <Facts facts={[["Who", referenceList(item.actors)], ["Uses", referenceList(item.uses)]]} />
              </Card>
            ))}
          </Section>
          <Section title="What it announces" empty={lists.events.length === 0}>
            {lists.events.map((item) => (
              <Card key={item.name} {...drawn("events", item)}>
                <Facts facts={fieldFacts(item.fields)} />
              </Card>
            ))}
          </Section>
          <Section title="What it stores" empty={lists.stores.length === 0}>
            {lists.stores.map((item) => (
              <Card key={item.name} {...drawn("stores", item)} hint={item.kind}>
                <Facts facts={[["Keeps", referenceList(item.keeps)]]} />
              </Card>
            ))}
          </Section>
          <Section title="Screens" empty={lists.screens.length === 0}>
            {lists.screens.map((item) => (
              <Card key={item.name} {...drawn("screens", item)}>
                <Facts facts={[["Who", referenceList(item.actors)], ["Uses", referenceList(item.uses)]]} />
              </Card>
            ))}
          </Section>
          <Section title="Kinds" empty={lists.kinds.length === 0}>
            {lists.kinds.map((item) => (
              <Card key={item.name} {...drawn("kinds", item)} hint={item.extends && `Extends ${item.extends}`}>
                <Facts facts={[...fieldFacts(item.fields), ["Written in code", item.codeReason]]} />
              </Card>
            ))}
          </Section>
          <Section title="Imports" empty={context.imports.length === 0}>
            {context.imports.map((entry) => {
              const key = itemKey(context.name, "imports", entry.name);
              const difference = differences.get(key);
              const held = marks.get(key);
              const open = isDirectoryReference(entry.sentence) ? openModule(entry.sentence) : null;
              return (
                <li key={entry.name} className="space-y-1 text-xs">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className={cn("font-medium", difference?.state === "removed" && "line-through")}>
                      {entry.name}
                    </span>
                    <code className="min-w-0 break-all text-muted-foreground">{entry.sentence}</code>
                    {open && (
                      <Button variant="ghost" size="icon-xs" onClick={open} aria-label={`Open ${entry.name}`}>
                        <ExternalLink />
                      </Button>
                    )}
                    <ItemBadges difference={difference} marks={held} />
                  </div>
                  <ItemNotes difference={difference} marks={held} />
                </li>
              );
            })}
          </Section>
          {children}
        </div>
      </div>
      {context.unread.length > 0 && (
        <p className="px-4 pb-3 text-xs text-amber-800 dark:text-amber-300">
          Not drawn here: {context.unread.join(", ")}. See Source.
        </p>
      )}
    </div>
  );
}
