import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DeployRefusal, type DeployClient } from "../../deploy/deploy-client";
import type { EnvironmentView } from "../../deploy/use-deployments";
import { EnvironmentPanel } from "./EnvironmentPanel";

afterEach(() => cleanup());

function view(overrides: Record<string, unknown>, call: (id: string, request?: unknown) => Promise<unknown>): EnvironmentView {
  const client = {
    supports: (feature: string) => ["suspend", "rollback", "targets", "variables", "logs", "scale", "scale.toZero"].includes(feature),
    call: vi.fn(call),
    requireFor: () => undefined,
  } as unknown as DeployClient;
  return {
    key: "env_1",
    controlPlane: { address: "https://cp.test", name: "Acme", client },
    project: { id: "prj_1", name: "Api" },
    stage: { id: "stg_1", name: "Production", slug: "production" },
    app: { id: "app_1" },
    environment: {
      id: "env_1",
      suspended: false,
      health: "healthy",
      replicas: 1,
      readyReplicas: 1,
      url: "https://api.example.test",
      currentDeploymentId: "dep_1",
      configurationChanged: null,
      placement: { kind: "target", targetId: "tgt_1", namespace: null, name: "this computer", provider: null },
      ...overrides,
    },
  } as unknown as EnvironmentView;
}

describe("an environment in the Deployments tab", () => {
  it("offers Resume for a suspended one and resumes it", async () => {
    const onChanged = vi.fn();
    const v = view({ suspended: true }, async (id) => {
      if (id === "getTarget") return { body: { isolated: true } };
      return { body: {} };
    });
    render(<EnvironmentPanel view={v} onChanged={onChanged} />);
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(v.controlPlane.client.call).toHaveBeenCalledWith("resume", { path: { environment: "env_1" } });
  });

  it("says a suspended environment its user closed was closed by the user, with Resume", async () => {
    const v = view({ suspended: true, suspendedReason: "finished" }, async () => ({ body: { isolated: true } }));
    render(<EnvironmentPanel view={v} onChanged={() => undefined} />);
    expect(screen.getByText("closed by the user")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Resume" })).toBeTruthy();
  });

  it("says that sessions and deployments run with the user's own access on a target that is not isolated", async () => {
    const v = view({}, async () => ({ body: { isolated: false } }));
    render(<EnvironmentPanel view={v} onChanged={() => undefined} />);
    expect(await screen.findByText(/run with your own access/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("sends the Scale to zero switch through scale as scaleToZero alone, and shows a refusal at it", async () => {
    const onChanged = vi.fn();
    const v = view({ scaleToZero: false, limits: { scaleToZero: "optional" } }, async (id) => {
      if (id === "scale") throw new DeployRefusal(409, "version_not_wakeable", "Version 2.1.0 declares no TCP port open to the network.");
      return { body: { isolated: true } };
    });
    render(<EnvironmentPanel view={v} onChanged={onChanged} />);
    fireEvent.click(screen.getByRole("switch", { name: "Scale to zero" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/declares no TCP port open to the network/);
    expect(v.controlPlane.client.call).toHaveBeenCalledWith("scale", { path: { environment: "env_1" }, body: { scaleToZero: true } });
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("shows Scaled to zero in place of the ready count, and a failing scale with its detail beneath", () => {
    const v = view(
      {
        scaledToZero: true,
        readyReplicas: 0,
        scaleToZero: true,
        limits: { scaleToZero: "required" },
        scaleStatus: "failing",
        scaleErrorCode: "rollout_failed",
        scaleErrorMessage: "The app's instances keep exiting (exit code 1).",
        scaleErrorDetail: "Error: connect ECONNREFUSED 10.0.3.7:5432",
      },
      async () => ({ body: { isolated: true } }),
    );
    render(<EnvironmentPanel view={v} onChanged={() => undefined} />);
    expect(screen.getByText("Scaled to zero")).toBeTruthy();
    expect(screen.queryByText("0/1 ready")).toBeNull();
    expect(screen.getByText("This placement scales every environment to zero")).toBeTruthy();
    expect(screen.getByRole("switch", { name: "Scale to zero" }).hasAttribute("disabled")).toBe(true);
    const standing = screen.getByRole("status");
    expect(standing.textContent).toContain("The app's instances keep exiting (exit code 1).");
    expect(standing.textContent).toContain("Error: connect ECONNREFUSED 10.0.3.7:5432");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
