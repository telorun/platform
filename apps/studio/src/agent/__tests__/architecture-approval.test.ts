import { describe, expect, it } from "vitest";
import { example } from "../../test-support/architecture-examples";
import { approvalHash, approvalLine, approvedHashes, proposalTurns } from "../architecture-approval";
import { applyRecord } from "../records";
import type { ChatMessage, FileChange } from "../types";

const user = (text: string, over: Partial<Extract<ChatMessage, { role: "user" }>> = {}): ChatMessage => ({
  id: text,
  role: "user",
  text,
  ...over,
});

const reply = (id: string, path: string, status: FileChange["status"]): ChatMessage => ({
  id,
  role: "assistant",
  parts: [],
  summary: {
    files: [{ path, status, before: null, after: null, added: 1, removed: 0, firstLine: 1, checkExitCode: null }],
    check: null,
    runs: [],
    usage: {},
  },
});

describe("the approving line", () => {
  it("names a target by the first 12 hex digits of its SHA-256, as the agent does", async () => {
    const target = example("workspace/apps/room-booking/architecture.desired.yaml");
    const hash = await approvalHash(new TextEncoder().encode(target));
    expect(approvalLine([hash])).toBe("Approve architecture eb85c7d25e9c");
  });

  it("approves only as an admitted message that is the line and nothing else", () => {
    const file = { id: "a", name: "a.txt", mediaType: "text/plain", size: 1 };
    const approved = approvedHashes([
      user("Approve architecture eb85c7d25e9c 5daa74fc1333"),
      user("Approve architecture 111111111111."),
      user("Looks good. Approve architecture 222222222222"),
      user("Approve architecture 333333333333", { attachments: [file] }),
      user("Approve architecture 444444444444", { local: true }),
    ]);
    expect([...approved]).toEqual(["eb85c7d25e9c", "5daa74fc1333"]);
  });

  it("counts as a proposal a turn that wrote a target, not one that removed it", () => {
    const messages = [
      reply("proposed", "apps/shop/architecture.desired.yaml", "created"),
      reply("built", "apps/shop/architecture.desired.yaml", "deleted"),
      reply("described", "apps/shop/architecture.yaml", "modified"),
    ];
    expect(proposalTurns(messages)).toEqual(["proposed"]);
  });
});

describe("a tool call's start", () => {
  it("is known only for a call received from the running turn", () => {
    const call = { id: 1, data: { type: "tool-call", toolCall: { id: "c", name: "run_subagent" } } };
    const startedAt = (messages: ChatMessage[]) => {
      const [first] = messages;
      return first.role === "assistant" && first.parts[0].kind === "tool" ? first.parts[0].tool.startedAt : null;
    };
    expect(startedAt(applyRecord([], "t", call, 5000))).toBe(5000);
    expect(startedAt(applyRecord([], "t", call))).toBeUndefined();
  });
});
