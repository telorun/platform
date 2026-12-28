import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { runBarShowsSession, SessionStatusChip, sessionRetryable } from "../ui/SessionStatusChip";
import type { WorkspaceSessionState } from "../workspace-session";

afterEach(cleanup);

function running(syncProblem: string | null): WorkspaceSessionState {
  return { phase: "live", problem: null, progress: null, status: { kind: "running" }, syncProblem } as unknown as WorkspaceSessionState;
}

describe("the chip of a running session", () => {
  it("says the files are not synced, and why, beside Try again", () => {
    const session = running("The workspace could not be synced to its session: Couldn't reach https://s1.test");
    render(<SessionStatusChip session={session} />);
    expect(screen.queryByText("Session running")).toBeNull();
    expect(screen.getByText("Files not synced").getAttribute("data-tooltip")).toBe(session.syncProblem);
    expect(sessionRetryable(session)).toBe(true);
    // The header holds Try again, so the header says it.
    expect(runBarShowsSession(session, false)).toBe(false);
  });

  it("says running, with nothing to try again, once they are", () => {
    const session = running(null);
    render(<SessionStatusChip session={session} />);
    expect(screen.getByText("Session running")).toBeTruthy();
    expect(sessionRetryable(session)).toBe(false);
  });
});
