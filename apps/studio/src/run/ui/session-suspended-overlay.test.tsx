import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { RunRecord } from "../context";
import { SessionSuspendedOverlay } from "./SessionSuspendedOverlay";

let state: Record<string, unknown> = {};
vi.mock("../context", async (original) => ({ ...(await original<typeof import("../context")>()), useRun: () => state }));

afterEach(cleanup);

function shown(session: string, status: Record<string, unknown>) {
  const run = { app: "my-todos", appPath: "/w/a/telo.yaml", status } as RunRecord;
  state = {
    session: { status: { kind: session } },
    isStartingApp: () => false,
    runWaitFor: () => null,
  };
  const onRun = vi.fn();
  render(<SessionSuspendedOverlay run={run} onRun={onRun} />);
  return onRun;
}

const SUSPENDED = { kind: "ended", reason: "the session was suspended" };

describe("the output of a run its session's suspension ended", () => {
  it("is covered by what happened, offering to run again or to show the output", () => {
    const onRun = shown("suspended", SUSPENDED);
    expect(screen.getByText("Session suspended")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Run again" }));
    expect(onRun).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Show output" }));
    expect(screen.queryByText("Session suspended")).toBeNull();
  });

  it.each([
    ["running", SUSPENDED],
    ["suspended", { kind: "exited", code: 0 }],
  ])("is not covered with the session %s and the run %o", (session, status) => {
    shown(session, status);
    expect(screen.queryByText("Session suspended")).toBeNull();
  });
});
