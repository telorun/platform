import { Check, MessageSquarePlus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { approvalHash, approvalLine, changeProposalPrompt } from "../../agent";
import { ActionButton } from "./ActionButton";
import type { TargetFile } from "./ArchitectureTab";
import { relativeTo, useArchitectureWorkspace, type ArchitectureWorkspace } from "./architecture-workspace-context";
import { StateBadge } from "./marks";
import { useArchitectureAgent, useConversationTargets, type ArchitectureAgent } from "./use-architecture-agent";
import { messageOf, useWorkspaceRevision } from "./use-architecture-workspace";

export interface TargetHeaderProps {
  target: TargetFile;
  /** A turn of the open conversation changed this file. */
  changed: boolean;
  /** The hashes approved in the open conversation. */
  approved: ReadonlySet<string>;
  agent: ArchitectureAgent | null;
  workspace: ArchitectureWorkspace;
}

/** The hash of the file as it is stored; null until read, and where it cannot be. */
function useStoredHash(path: string, { readBytes, changes }: ArchitectureWorkspace) {
  const revision = useWorkspaceRevision(changes);
  const [hash, setHash] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    readBytes(path)
      .then(approvalHash)
      .then(
        (next) => !cancelled && setHash(next),
        // A file that is gone has no state; the tab says so itself.
        () => !cancelled && setHash(null),
      );
    return () => {
      cancelled = true;
    };
  }, [path, revision, readBytes]);
  return hash;
}

/** How a target stands in the open conversation, and what can be done with it. */
export function TargetHeader({ target, changed, approved, agent, workspace }: TargetHeaderProps) {
  const { filePath, parses, flush } = target;
  const hash = useStoredHash(filePath, workspace);
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);

  const run = async (work: () => Promise<void>) => {
    setError(null);
    try {
      await work();
    } catch (failure) {
      setError(messageOf(failure));
    }
  };

  const approve = () =>
    run(async () => {
      setSending(true);
      try {
        await flush();
        agent!.send(approvalLine([await approvalHash(await workspace.readBytes(filePath))]));
      } finally {
        setSending(false);
      }
    });

  const state = hash === null || approved.has(hash) ? null : changed ? "Waiting for approval" : "Not built yet";

  return (
    <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-zinc-200 dark:border-zinc-800 px-4 py-2">
      {state && <StateBadge state={state} />}
      <div className="ml-auto flex flex-wrap items-center gap-2">
        {agent && (
          <>
            <ActionButton
              size="xs"
              blocked={parses ? agent.blocked : "The file does not parse. Correct it in Source first."}
              onClick={() => !sending && void approve()}
            >
              <Check />
              Approve
            </ActionButton>
            <ActionButton
              size="xs"
              variant="outline"
              onClick={() => agent.ask(changeProposalPrompt(relativeTo(workspace.rootDir, filePath)))}
            >
              <MessageSquarePlus />
              Request changes
            </ActionButton>
          </>
        )}
        <ActionButton
          size="xs"
          variant="destructive"
          blocked={workspace.discardBlocked}
          onClick={() =>
            void run(async () => {
              await flush();
              await workspace.discard(filePath);
            })
          }
        >
          <Trash2 />
          Discard
        </ActionButton>
      </div>
      {error && (
        <p role="alert" className="w-full text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

/** The header of the open tab, over the open conversation. */
export function ConversationTargetHeader({ target }: { target: TargetFile }) {
  const workspace = useArchitectureWorkspace();
  const agent = useArchitectureAgent();
  const { changed, approved } = useConversationTargets();
  if (!workspace) return null;
  return (
    <TargetHeader
      target={target}
      changed={changed.has(target.filePath)}
      approved={approved}
      agent={agent}
      workspace={workspace}
    />
  );
}
