import { Check, ExternalLink, MessageSquarePlus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { cn } from "@/lib/utils";
import { approvalHash, approvalLine, changeItemPrompt, changeProposalPrompt, changeRulePrompt } from "../../agent";
import { ARCHITECTURE_FILE } from "../../architecture/architecture-files";
import { compareArchitectures, type Difference } from "../../architecture/compare-architecture";
import { labelOf } from "../../architecture/labels";
import {
  readArchitecture,
  type Architecture,
  type ArchitectureContext,
  type ArchitectureRead,
} from "../../architecture/read-architecture";
import { contextKey, itemKey } from "../../architecture/references";
import { pathDirname, pathJoin } from "../../loader/paths";
import { Button } from "../ui/button";
import { ActionButton } from "./ActionButton";
import { relativeTo, useArchitectureWorkspace, type ArchitectureWorkspace } from "./architecture-workspace-context";
import { ItemBadges, StateBadge } from "./marks";
import { useArchitectureAgent, useConversationTargets, type ArchitectureAgent } from "./use-architecture-agent";
import { existing, messageOf, useWorkspaceRevision } from "./use-architecture-workspace";

interface Waiting {
  path: string;
  hash: string;
  read: ArchitectureRead;
  /** What is built, where there is a file that parses. */
  built: Architecture | null;
}

/** The targets that exist and are not approved as they stand; undefined until read. */
function useWaiting(
  targets: readonly string[],
  approved: ReadonlySet<string>,
  { readFile, readBytes, listDir, changes }: ArchitectureWorkspace,
) {
  const revision = useWorkspaceRevision(changes);
  const [found, setFound] = useState<Waiting[]>();
  const [error, setError] = useState<string | null>(null);
  const key = targets.join("\0");

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      const paths = key ? key.split("\0") : [];
      const built = (path: string) => pathJoin(pathDirname(path), ARCHITECTURE_FILE);
      const present = await existing([...paths, ...paths.map(built)], listDir);
      return Promise.all(
        paths
          .filter((path) => present.has(path))
          .map(async (path): Promise<Waiting> => {
            const current = present.has(built(path)) ? readArchitecture(await readFile(built(path))) : null;
            return {
              path,
              hash: await approvalHash(await readBytes(path)),
              read: readArchitecture(await readFile(path)),
              built: current?.ok ? current.architecture : null,
            };
          }),
      );
    };
    load().then(
      (result) => {
        if (cancelled) return;
        setFound(result);
        setError(null);
      },
      (failure) => !cancelled && setError(messageOf(failure)),
    );
    return () => {
      cancelled = true;
    };
  }, [key, revision, readFile, readBytes, listDir]);

  // Libraries first, since they are built first.
  const library = (entry: Waiting) => entry.read.ok && entry.read.architecture.type === "library";
  const waiting = found
    ?.filter((entry) => !approved.has(entry.hash))
    .sort((a, b) => Number(library(b)) - Number(library(a)) || a.path.localeCompare(b.path));
  return { waiting, error };
}

function ContextSummary({
  context,
  differences,
  isNew,
  agent,
}: {
  context: ArchitectureContext;
  differences: ReadonlyMap<string, Difference>;
  isNew: (key: string) => boolean;
  agent: ArchitectureAgent | null;
}) {
  const coded = context.lists.kinds.filter((kind) => {
    const key = itemKey(context.name, "kinds", kind.name);
    return kind.codeReason && (isNew(key) || differences.get(key)?.members.includes("codeReason"));
  });
  const ask = (label: string, prompt: string) =>
    agent && (
      <Button
        variant="ghost"
        size="icon-xs"
        onClick={() => agent.ask(prompt)}
        aria-label={`Request changes to ${label}`}
        data-tooltip="Request changes"
      >
        <MessageSquarePlus />
      </Button>
    );
  return (
    <div className="space-y-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <h5 className="font-semibold">{labelOf(context.name)}</h5>
        <ItemBadges difference={differences.get(contextKey(context.name))} />
      </div>
      {context.description && <p className="text-muted-foreground">{context.description}</p>}
      {context.lists.rules.length > 0 && (
        <ul aria-label={`Rules of ${labelOf(context.name)}`} className="space-y-1">
          {context.lists.rules.map((rule) => {
            const key = itemKey(context.name, "rules", rule.name);
            const difference = differences.get(key);
            const removed = difference?.state === "removed";
            return (
              <li key={rule.name} className="flex items-start gap-1">
                <div className="min-w-0 flex-1">
                  <span className={cn(removed && "line-through")}>{rule.statement ?? labelOf(rule.name)}</span>{" "}
                  <ItemBadges
                    difference={difference}
                    marks={rule.notMet ? [{ state: "Not met", detail: rule.notMet }] : undefined}
                  />
                  {!removed && isNew(key) && rule.examples.length === 0 && (
                    <span className="block text-amber-800 dark:text-amber-300">No examples.</span>
                  )}
                </div>
                {!removed &&
                  ask(labelOf(rule.name), changeRulePrompt(rule.statement ?? labelOf(rule.name)))}
              </li>
            );
          })}
        </ul>
      )}
      {coded.map((kind) => (
        <div key={kind.name} className="flex items-start gap-1">
          <p className="min-w-0 flex-1">
            <span className="font-medium">{labelOf(kind.name)}</span> is written in code: {kind.codeReason} Approving
            covers it and its test code.
          </p>
          {ask(labelOf(kind.name), changeItemPrompt("kind", labelOf(kind.name), labelOf(context.name)))}
        </div>
      ))}
    </div>
  );
}

function TargetSummary({
  entry,
  agent,
  workspace,
  onDiscard,
}: {
  entry: Waiting;
  agent: ArchitectureAgent | null;
  workspace: ArchitectureWorkspace;
  onDiscard: () => void;
}) {
  const path = relativeTo(workspace.rootDir, entry.path);
  const { read, built } = entry;
  const comparison = read.ok && built ? compareArchitectures(read.architecture, built) : null;
  const architecture = comparison?.merged ?? (read.ok ? read.architecture : null);
  const differences = comparison?.differences ?? new Map<string, Difference>();
  // With nothing built, everything a target names is new.
  const isNew = (key: string) => !built || differences.get(key)?.state === "added";
  const name = architecture?.name ? labelOf(architecture.name) : path;

  return (
    <article aria-label={name} className="space-y-2 border-t border-border px-3 py-2">
      <div className="flex flex-wrap items-center gap-1.5">
        <h4 className="text-sm font-semibold">{name}</h4>
        {architecture?.type && (
          <span className="text-muted-foreground">
            {architecture.type === "library" ? "Shared library" : "Application"}
          </span>
        )}
        <Button
          variant="link"
          size="xs"
          className="ml-auto h-auto max-w-full min-w-0 px-0 font-mono"
          onClick={() => workspace.openFile(entry.path)}
        >
          <ExternalLink />
          <span className="truncate">{path}</span>
        </Button>
      </div>
      {!read.ok && <p className="text-destructive">This file does not parse: line {read.line}.</p>}
      {architecture?.contexts.map((context) => (
        <ContextSummary
          key={context.name}
          context={context}
          differences={differences}
          isNew={isNew}
          agent={agent}
        />
      ))}
      <div className="flex flex-wrap gap-2">
        {agent && (
          <ActionButton size="xs" variant="outline" onClick={() => agent.ask(changeProposalPrompt(path))}>
            <MessageSquarePlus />
            Request changes
          </ActionButton>
        )}
        <ActionButton size="xs" variant="destructive" blocked={workspace.discardBlocked} onClick={onDiscard}>
          <Trash2 />
          Discard
        </ActionButton>
      </div>
    </article>
  );
}

export interface ProposalCardProps {
  /** The targets turns of the conversation changed, by the editor's paths. */
  targets: readonly string[];
  approved: ReadonlySet<string>;
  agent: ArchitectureAgent | null;
  workspace: ArchitectureWorkspace;
}

/** What waits for approval in the conversation, drawn from the files. Nothing
 *  where nothing does. */
export function ProposalCard({ targets, approved, agent, workspace }: ProposalCardProps) {
  const { waiting, error: readError } = useWaiting(targets, approved, workspace);
  const [failure, setFailure] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const error = failure ?? readError;

  const run = async (work: () => Promise<void>) => {
    setFailure(null);
    try {
      await work();
    } catch (thrown) {
      setFailure(messageOf(thrown));
    }
  };

  if (!waiting?.length) return error ? <p role="alert" className="text-xs text-destructive">{error}</p> : null;

  const approve = () =>
    run(async () => {
      setSending(true);
      try {
        await workspace.flushPending();
        const hashes = await Promise.all(waiting.map(async ({ path }) => approvalHash(await workspace.readBytes(path))));
        agent!.send(approvalLine(hashes));
      } finally {
        setSending(false);
      }
    });
  const unparsed = waiting.some((entry) => !entry.read.ok);

  return (
    <section aria-label="Proposed architecture" className="rounded-md border border-border text-xs">
      <header className="flex flex-wrap items-center gap-2 px-3 py-2">
        <h3 className="text-sm font-medium">Proposed architecture</h3>
        <StateBadge state="Waiting for approval" />
      </header>
      {waiting.map((entry) => (
        <TargetSummary
          key={entry.path}
          entry={entry}
          agent={agent}
          workspace={workspace}
          onDiscard={() =>
            void run(async () => {
              await workspace.flushPending();
              await workspace.discard(entry.path);
            })
          }
        />
      ))}
      {agent && (
        <footer className="border-t border-border px-3 py-2">
          <ActionButton
            size="xs"
            blocked={unparsed ? "A file does not parse. Correct it in Source first." : agent.blocked}
            hint={waiting.length > 1 ? `Approves all ${waiting.length}` : undefined}
            onClick={() => !sending && void approve()}
          >
            <Check />
            Approve
          </ActionButton>
        </footer>
      )}
      {error && (
        <p role="alert" className="px-3 pb-2 text-destructive">
          {error}
        </p>
      )}
    </section>
  );
}

/** A card a newer proposal took the place of. */
export function ReplacedProposal() {
  return (
    <div className="flex items-center gap-2 rounded-md border border-border px-3 py-2 text-xs text-muted-foreground">
      <span>Proposed architecture</span>
      <StateBadge state="Replaced" />
    </div>
  );
}

/** The card of the open conversation. */
export function ConversationProposal() {
  const workspace = useArchitectureWorkspace();
  const agent = useArchitectureAgent();
  const { changed, approved } = useConversationTargets();
  if (!workspace) return null;
  return <ProposalCard targets={[...changed]} approved={approved} agent={agent} workspace={workspace} />;
}
