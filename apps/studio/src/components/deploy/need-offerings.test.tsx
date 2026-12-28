import type { NeedClaim } from "@telorun/deploy-protocol";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { EnvironmentView } from "../../deploy/use-deployments";
import { chooseOption } from "../../test-support/choice-select";
import { DATABASE as database, deployHost, type DeployHostOptions } from "./__fixtures__/deploy-host";
import { EnvironmentPanel } from "./EnvironmentPanel";

afterEach(() => cleanup());

const claim: NeedClaim = {
  id: "clm_c0123456789abcdefghijklmn",
  environmentId: "env",
  appId: "app",
  need: "db",
  detachedAt: null,
  detachedFrom: null,
  offering: "postgres",
  state: "ready",
  message: null,
  deletesAt: null,
};

interface Options {
  features?: readonly string[];
  /** The protocol's fake makes no claims, so the ones a test starts with are served through its handlers. */
  claims?: NeedClaim[];
  role?: "admin" | "deployer";
  deployed?: boolean;
}

/** An environment of the protocol's in-memory host beside a provisioner registered as `postgres`. */
async function environment({ features, claims = [], role = "admin", deployed = true }: Options = {}) {
  const held = [...claims];
  const handlers: DeployHostOptions["handlers"] = () => ({
    listNeedClaims: () => ({ status: 200, body: { items: held, nextCursor: null } }),
    deleteNeedClaim: ({ parameters }) => {
      const at = held.findIndex((one) => one.id === parameters.claim);
      held[at] = { ...held[at]!, state: "deleting" };
      return { status: 202, body: held[at] };
    },
  });
  const { host, client, controlPlane, project, stage, app: appOf, register } = deployHost({ features, handlers });
  const provisioner = appOf("postgres", true);
  const { app, environment: made } = appOf("shop");
  if (features === undefined || features.includes("needOfferings")) await register("postgres", provisioner.environment.id);
  if (deployed) {
    const deployment = host.deploy(made, { principal: { type: "token", id: "tok_1", name: "Test" } } as never, {
      trigger: "deploy",
      version: { type: "oci", ref: "oci://ghcr.io/acme/shop", version: "1.0.0", digest: null, integrity: null },
      runtime: null,
    });
    const need = { path: "db", type: database, version: null, features: [], optional: false, required: true, fields: { url: { required: true, sensitive: true } } };
    deployment.spec = { needsReport: { needs: [need] } } as never;
  }
  const view = {
    key: made.id,
    controlPlane,
    project: { ...project, role },
    stage,
    app,
    environment: made,
  } as unknown as EnvironmentView;
  const saved = async () => (await client.call("listNeeds", { path: { environment: made.id } })).body.items.map(({ need, fields, offering }) => ({ need, fields, offering }));
  return { view, saved };
}

async function open(view: EnvironmentView, panel: "Needs" | "Need claims") {
  render(<EnvironmentPanel view={view} onChanged={() => undefined} />);
  fireEvent.click(screen.getByRole("button", { name: panel }));
}

describe("the Needs panel", () => {
  it("saves the offering chosen for a need", async () => {
    const { view, saved } = await environment();
    await open(view, "Needs");
    expect(await screen.findByText("The next deployment supplies it from offering postgres")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Supply db" }));
    fireEvent.click(screen.getByRole("radio", { name: "Offering" }));
    await chooseOption(screen.getByRole("combobox", { name: "Offering for db" }), "postgres — version 18.7.0, no features");
    fireEvent.click(screen.getByRole("button", { name: "Use offering" }));
    await waitFor(async () => expect(await saved()).toEqual([{ need: "db", fields: [], offering: "postgres" }]));
  });

  it("warns what becomes of a claim before values typed over it are saved", async () => {
    const { view, saved } = await environment({ claims: [claim] });
    await open(view, "Needs");
    fireEvent.click(await screen.findByRole("button", { name: "Supply db" }));
    fireEvent.click(screen.getByRole("radio", { name: "Values" }));
    expect(screen.getByText(/the claim is detached, and its data is deleted 30 days later/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText("url"), { target: { value: "postgres://elsewhere" } });
    fireEvent.click(screen.getByRole("button", { name: "Save values" }));
    await waitFor(async () => expect(await saved()).toEqual([{ need: "db", fields: ["url"], offering: null }]));
  });

  it("says that needs are listed after the first deployment", async () => {
    const { view } = await environment({ deployed: false });
    await open(view, "Needs");
    expect(await screen.findByText("Needs are listed after the first deployment.")).toBeTruthy();
  });

  it("is not there, nor Need claims, on a control plane that advertises neither offerings nor claims", async () => {
    const { view } = await environment({ features: ["needs"] });
    render(<EnvironmentPanel view={view} onChanged={() => undefined} />);
    expect(screen.queryByRole("button", { name: "Needs" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Need claims" })).toBeNull();
  });
});

describe("the Need claims section", () => {
  const detached: NeedClaim = { ...claim, need: null, detachedFrom: "db", deletesAt: "2027-01-20T00:00:00Z" };

  it("deletes a detached claim for an admin once the loss is confirmed", async () => {
    const { view } = await environment({ claims: [detached] });
    await open(view, "Need claims");
    fireEvent.click(await screen.findByRole("button", { name: "Delete the claim of db from postgres" }));
    const dialog = screen.getByRole("alertdialog");
    expect(dialog.textContent).toContain("its data and credentials — is deleted now");
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("deleting")).toBeTruthy();
  });

  it("offers no Delete to who is not an admin", async () => {
    const { view } = await environment({ claims: [detached], role: "deployer" });
    await open(view, "Need claims");
    expect(await screen.findByText("Deleting a claim needs the project role admin.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Delete/ })).toBeNull();
  });
});
