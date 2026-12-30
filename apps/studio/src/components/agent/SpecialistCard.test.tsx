import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { ToolCallView } from "@/agent";
import { MessageBlock } from "./MessageBlock";

afterEach(cleanup);

const call = (over: Partial<ToolCallView>): ToolCallView => ({
  toolCallId: "c",
  name: "run_subagent",
  state: "running",
  ...over,
});

const reply = (pending: boolean, ...tools: ToolCallView[]) => (
  <MessageBlock
    message={{ id: "t", role: "assistant", pending, parts: tools.map((tool) => ({ kind: "tool", tool })) }}
    questionCards
    answerable={false}
    onAnswer={() => undefined}
  />
);

describe("a specialist's card", () => {
  it("names the specialist, its task and how long it has been working", () => {
    render(
      reply(
        true,
        call({
          args: { subagent_type: "backend_builder", description: "Build Rooms and Bookings", prompt: "Build." },
          startedAt: Date.now() - 125_000,
        }),
      ),
    );
    const card = screen.getByRole("group", { name: "Backend builder" });
    expect(card).toHaveTextContent("Build Rooms and Bookings");
    expect(card).toHaveTextContent(/Working for 2 min/);
    expect(card).not.toHaveTextContent("Build.");
  });

  it("shows the answer, and reads a call without a type as a general helper", () => {
    render(
      reply(
        false,
        call({ state: "done", args: { subagent_type: "reviewer" }, output: "Verdict: **blocked**" }),
        call({ toolCallId: "d", state: "done", args: { description: "Look it up" }, output: "Found." }),
      ),
    );
    expect(screen.getByRole("group", { name: "Reviewer" })).toHaveTextContent("Verdict: blocked");
    expect(screen.getByRole("group", { name: "General helper" })).toHaveTextContent("Found.");
    // Two calls in a row are not folded into one line of steps.
    expect(screen.queryByText("2 steps")).not.toBeInTheDocument();
  });
});
