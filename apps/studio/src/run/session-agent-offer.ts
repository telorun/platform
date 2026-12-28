import type { WorkspaceSessionState } from "./workspace-session";

/** Whether the workspace's session offers its agent: not while no one is signed in, since nothing would answer, nor once
 *  the control plane says it has none. Until it has said, it is taken to. */
export function sessionOffersAgent(session: Pick<WorkspaceSessionState, "phase" | "agentOffered"> | null): boolean {
  return session?.phase !== "signed-out" && session?.agentOffered !== false;
}
