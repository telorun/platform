import { sha256HexOfBytes } from "./hash";
import type { AssistantMessage, ChatMessage } from "./types";

/**
 * What a conversation says of the architecture targets: which of them its turns
 * changed, and which bytes the user approved in it. The approval is a user
 * message the agent reads, so its form is the agent's: see "The architecture of
 * a module" in the authoring agent's README.
 */

const APPROVAL_LINE = /^Approve architecture [0-9a-f]{12}( [0-9a-f]{12})*$/;

const TARGET_PATH = /(^|\/)architecture\.desired\.yaml$/;

/** What an approval names a target file by. */
export async function approvalHash(bytes: Uint8Array): Promise<string> {
  return (await sha256HexOfBytes(bytes)).slice(0, 12);
}

export function approvalLine(hashes: readonly string[]): string {
  return `Approve architecture ${hashes.join(" ")}`;
}

/** The hashes the user approved: of the messages that are the approving line and
 *  nothing else, and that the agent admitted. */
export function approvedHashes(messages: readonly ChatMessage[]): Set<string> {
  return new Set(
    messages.flatMap((message) =>
      message.role === "user" &&
      !message.local &&
      !message.attachments?.length &&
      APPROVAL_LINE.test(message.text)
        ? message.text.split(" ").slice(2)
        : [],
    ),
  );
}

function changedBy(message: AssistantMessage) {
  return (message.summary?.files ?? []).filter((file) => TARGET_PATH.test(file.path));
}

/** The targets the conversation's turns changed, by the path the agent names. */
export function changedTargets(messages: readonly ChatMessage[]): string[] {
  return [
    ...new Set(
      messages.flatMap((message) => (message.role === "assistant" ? changedBy(message).map((file) => file.path) : [])),
    ),
  ];
}

/** The turns that wrote a target, oldest first: each made a proposal. */
export function proposalTurns(messages: readonly ChatMessage[]): string[] {
  return messages.flatMap((message) =>
    message.role === "assistant" && changedBy(message).some((file) => file.status !== "deleted") ? [message.id] : [],
  );
}
