import { useMemo } from "react";
import { approvedHashes, changedTargets, useAgent, useAgentCompose } from "../../agent";

/** What the agent does with architecture files. */
export interface ArchitectureAgent {
  /** Why a message cannot be sent now; null when it can. */
  blocked: string | null;
  /** Sends `text` as it is, leaving the composer as the user left it. Throws
   *  where it could not be sent. */
  send: (text: string) => void;
  /** Puts `text` into the composer for the user to finish and send. */
  ask: (text: string) => void;
}

/** Null where the panel is not offered, and with an agent that does not keep
 *  architecture files: it would read the approving line as chat. */
export function useArchitectureAgent(): ArchitectureAgent | null {
  const agent = useAgent();
  const compose = useAgentCompose();
  if (!agent.architecture || !compose) return null;
  const blocked = agent.conversation?.archived
    ? "This conversation is archived."
    : agent.locked
      ? "Wait for the running turn to finish."
      : agent.canCompose
        ? null
        : "Open a workspace first.";
  return {
    blocked,
    send: (text) => {
      if (!agent.send(text)) {
        throw new Error(
          "The message was not sent. A turn is running, no workspace is open, or the conversation is archived.",
        );
      }
      agent.focusComposer();
    },
    ask: compose.compose,
  };
}

/** What the open conversation says of the workspace's targets, by the editor's
 *  paths. */
export function useConversationTargets(): { changed: ReadonlySet<string>; approved: ReadonlySet<string> } {
  const { messages, editorFile } = useAgent();
  return useMemo(
    () => ({
      changed: new Set(changedTargets(messages).flatMap((path) => editorFile(path) ?? [])),
      approved: approvedHashes(messages),
    }),
    [messages, editorFile],
  );
}
