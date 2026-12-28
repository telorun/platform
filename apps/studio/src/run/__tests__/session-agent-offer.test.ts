import { describe, expect, it } from "vitest";

import { sessionOffersAgent } from "../session-agent-offer";

describe("whether the agent's panel is offered", () => {
  it.each([
    ["signed out", { phase: "signed-out", agentOffered: null }, false],
    ["signed out of a control plane that had said it has one", { phase: "signed-out", agentOffered: true }, false],
    ["signed in, not told yet", { phase: "connecting", agentOffered: null }, true],
    ["signed in where there is one", { phase: "live", agentOffered: true }, true],
    ["signed in where there is none", { phase: "live", agentOffered: false }, false],
  ] as const)("%s: %o", (_name, session, offered) => {
    expect(sessionOffersAgent(session)).toBe(offered);
  });
});
