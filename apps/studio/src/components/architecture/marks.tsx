import {
  ArrowRightLeft,
  FileQuestion,
  FlaskConicalOff,
  Hammer,
  History,
  Hourglass,
  Pencil,
  Plus,
  Trash2,
  TriangleAlert,
  Unlink,
  type LucideIcon,
} from "lucide-react";
import { cn } from "@/lib/utils";
import type { Mark } from "../../architecture/architecture-marks";
import type { Difference } from "../../architecture/compare-architecture";
import { labelOf } from "../../architecture/labels";

/** A mark is always an icon and a word, never a colour alone. */

export type State =
  | Mark["state"]
  | "Added"
  | "Changed"
  | "Renamed"
  | "Removed"
  | "Not described"
  | "Waiting for approval"
  | "Not built yet"
  | "Replaced";

const STATES: Record<State, { icon: LucideIcon; tone: string }> = {
  Added: { icon: Plus, tone: "border-emerald-500/40 bg-emerald-500/10 text-emerald-800 dark:text-emerald-300" },
  Changed: { icon: Pencil, tone: "border-sky-500/40 bg-sky-500/10 text-sky-800 dark:text-sky-300" },
  Renamed: { icon: ArrowRightLeft, tone: "border-violet-500/40 bg-violet-500/10 text-violet-800 dark:text-violet-300" },
  Removed: { icon: Trash2, tone: "border-zinc-500/40 bg-zinc-500/10 text-zinc-700 dark:text-zinc-300" },
  Missing: { icon: Unlink, tone: "border-red-500/40 bg-red-500/10 text-red-700 dark:text-red-300" },
  "Not tested": { icon: FlaskConicalOff, tone: "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300" },
  "Not met": { icon: TriangleAlert, tone: "border-red-500/40 bg-red-500/10 text-red-700 dark:text-red-300" },
  "Not described": { icon: FileQuestion, tone: "border-zinc-500/40 bg-zinc-500/10 text-zinc-700 dark:text-zinc-300" },
  "Waiting for approval": { icon: Hourglass, tone: "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300" },
  "Not built yet": { icon: Hammer, tone: "border-zinc-500/40 bg-zinc-500/10 text-zinc-700 dark:text-zinc-300" },
  Replaced: { icon: History, tone: "border-zinc-500/40 bg-zinc-500/10 text-zinc-700 dark:text-zinc-300" },
};

export const DIFFERENCE_STATES = { added: "Added", changed: "Changed", renamed: "Renamed", removed: "Removed" } as const;

/** What the members of a thing are called where a change names them. */
const MEMBER_LABELS: Readonly<Record<string, string>> = {
  appliesTo: "Applies to",
  avoid: "Words to avoid",
  codeReason: "Why it is code",
  entities: "Parts",
  extends: "Extends",
  manifest: "File",
  notMet: "Not met",
  publishes: "Announces",
  reactsTo: "Reacts to",
  schedule: "Runs",
  formatVersion: "Format version",
};

export const memberLabel = (member: string) => MEMBER_LABELS[member] ?? labelOf(member);

export function StateBadge({ state, count }: { state: State; count?: number }) {
  const { icon: Icon, tone } = STATES[state];
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-px text-[10px] font-medium whitespace-nowrap",
        tone,
      )}
    >
      <Icon className="size-3" aria-hidden />
      {state}
      {count !== undefined && count > 1 ? ` ${count}` : ""}
    </span>
  );
}

/** The badges of one thing, and the sentences that explain them. */
export function ItemBadges({ difference, marks }: { difference?: Difference; marks?: readonly Mark[] }) {
  const states = [...new Set(marks?.map((mark) => mark.state) ?? [])];
  return (
    <>
      {difference && <StateBadge state={DIFFERENCE_STATES[difference.state]} />}
      {states.map((state) => (
        <StateBadge key={state} state={state} />
      ))}
    </>
  );
}

export function ItemNotes({
  difference,
  marks,
  unread,
}: {
  difference?: Difference;
  marks?: readonly Mark[];
  unread?: readonly string[];
}) {
  const changed = difference?.members ?? [];
  return (
    <>
      {difference?.from !== undefined && <p className="text-xs text-muted-foreground">Was “{labelOf(difference.from)}”.</p>}
      {changed.length > 0 && (
        <p className="text-xs text-muted-foreground">Changed here: {changed.map(memberLabel).join(", ")}.</p>
      )}
      {marks?.map((mark) => (
        <p
          key={`${mark.state}${mark.detail}`}
          // An untested rule is not wrong, only unproven.
          className={cn("text-xs", mark.state === "Not tested" ? "text-muted-foreground" : "text-red-700 dark:text-red-300")}
        >
          {mark.detail}
        </p>
      ))}
      {unread && unread.length > 0 && (
        <p className="text-xs text-amber-800 dark:text-amber-300">
          Not drawn here: {unread.join(", ")}. See Source.
        </p>
      )}
    </>
  );
}
