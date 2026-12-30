import { Map as MapIcon, RefreshCw } from "lucide-react";
import { useState } from "react";
import { refreshArchitecturePrompt } from "../../agent";
import {
  isDescribed,
  moduleFile,
  usersOf,
  type WorkspaceBox,
  type WorkspaceLink,
  type WorkspaceModule,
} from "../../architecture/workspace-map";
import { pathJoin } from "../../loader/paths";
import { cn } from "@/lib/utils";
import { ActionButton } from "../architecture/ActionButton";
import { StateBadge } from "../architecture/marks";
import type { ArchitectureAgent } from "../architecture/use-architecture-agent";
import { messageOf } from "../architecture/use-architecture-workspace";
import { SectionDivider, SectionHeader } from "./primitives";

export interface ArchitectureSectionProps {
  rootDir: string;
  modules: readonly WorkspaceModule[];
  graph: { boxes: readonly WorkspaceBox[]; links: readonly WorkspaceLink[] };
  /** Why the files could not be read. */
  error: string | null;
  activeTabId: string | null;
  mapActive: boolean;
  agent: ArchitectureAgent | null;
  onOpenFile: (path: string) => void;
  onOpenMap: () => void;
}

const ROW = "flex w-full items-center gap-1.5 px-4 py-0.5 select-none";
const ACTIVE = "bg-zinc-100 text-zinc-900 dark:bg-zinc-800 dark:text-zinc-100";
const IDLE = "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-900";

/** One row per application and shared library, and the map of them all. */
export function ArchitectureSection({
  rootDir,
  modules,
  graph,
  error,
  activeTabId,
  mapActive,
  agent,
  onOpenFile,
  onOpenMap,
}: ArchitectureSectionProps) {
  const [sendError, setSendError] = useState<string | null>(null);
  const refresh = (directory: string) => {
    try {
      agent!.send(refreshArchitecturePrompt(directory));
      setSendError(null);
    } catch (failure) {
      setSendError(messageOf(failure));
    }
  };
  if (modules.length === 0 && !error) return null;
  return (
    <>
      <SectionDivider />
      <section aria-label="Architecture" className="pb-1 pt-2">
        <SectionHeader label="Architecture" />
        {[error, sendError].map(
          (message) =>
            message && (
              <p key={message} role="alert" className="px-4 py-1 text-xs text-destructive">
                {message}
              </p>
            ),
        )}
        <ul>
          {modules.length > 1 && (
            <li>
              <button
                type="button"
                className={cn(ROW, "cursor-pointer text-left max-md:py-2.5", mapActive ? ACTIVE : IDLE)}
                aria-current={mapActive || undefined}
                onClick={onOpenMap}
              >
                <MapIcon className="size-3.5 shrink-0 text-zinc-400" aria-hidden />
                <span className="truncate">Workspace map</span>
              </button>
            </li>
          )}
          {modules.map((module) => {
            const path = pathJoin(rootDir, moduleFile(module));
            const users = usersOf(module, graph);
            const active = path === activeTabId;
            return (
              <li key={module.directory} className={cn(ROW, active ? ACTIVE : IDLE)}>
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left max-md:py-1.5"
                  aria-current={active || undefined}
                  onClick={() => onOpenFile(path)}
                >
                  <span className="block truncate">{module.name}</span>
                  {users.length > 0 && (
                    <span className="block truncate text-[11px] text-zinc-500">Used by {users.join(", ")}</span>
                  )}
                  {!isDescribed(module) && (
                    <span className="block">
                      <StateBadge state="Not described" />
                    </span>
                  )}
                </button>
                {agent && (
                  <ActionButton
                    variant="ghost"
                    size="icon-xs"
                    className="text-zinc-400 max-md:size-9"
                    aria-label={`Refresh ${module.name}`}
                    hint="Refresh: describe the module as it is"
                    blocked={
                      module.targetPath
                        ? "A proposal is open for this module. Build or discard it before refreshing."
                        : agent.blocked
                    }
                    onClick={() => refresh(module.directory)}
                  >
                    <RefreshCw />
                  </ActionButton>
                )}
              </li>
            );
          })}
        </ul>
      </section>
    </>
  );
}
