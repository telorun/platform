import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { Refusal } from "../../../../../telo/packages/deploy-protocol/nodejs/src/fixture-host/index";
import type { DeployControlPlane } from "../../deploy/control-planes";
import { chooseOption } from "../../test-support/choice-select";
import { deployHost } from "./__fixtures__/deploy-host";
import { NeedOfferings } from "./NeedOfferingsDialog";

afterEach(() => cleanup());

function open(...controlPlanes: DeployControlPlane[]) {
  render(<NeedOfferings controlPlanes={controlPlanes} onChanged={() => undefined} />);
  fireEvent.click(screen.getByRole("button", { name: "Need offerings" }));
}

/** A host whose projects can be deleted, besides what it serves by default. */
const DELETES_PROJECTS = { features: ["apps.create", "needs", "needOfferings", "needClaims", "projects.create"] };

/** A host with the offering `postgres` registered. */
async function registered(options?: Parameters<typeof deployHost>[0]) {
  const host = deployHost(options);
  await host.register("postgres", host.app("postgres", true).environment.id);
  return host;
}

const row = async (name: string) => screen.findByRole("listitem", { name: `Offering ${name}` });

describe("the Need offerings dialog", () => {
  it("lists an offering with where it runs, what it supplies and who may use it", async () => {
    const { controlPlane } = await registered();
    open(controlPlane);
    const facts = (await row("postgres")).querySelector("dl")!.textContent;
    expect(facts).toContain("Environmentapi / postgres / production");
    expect(facts).toContain("Targeteu-1");
    expect(facts).toContain("TypeDatabaseAccess of oci://ghcr.io/telorun/postgres");
    expect(facts).toContain("Version18.7.0");
    expect(facts).toContain("Featuresnone");
    expect(facts).toContain("Projectsall projects");
    expect(facts).toContain("New claimsopen");
    expect(facts).toContain("Availabilityavailable");
  });

  it("says what an offering is where there is none", async () => {
    open(deployHost().controlPlane);
    expect((await screen.findByRole("link", { name: "Read about need offerings" })).getAttribute("href")).toContain("docs/need-offerings.md");
    expect(screen.getByText(/No need offerings yet/)).toBeTruthy();
  });

  it("shows why the list cannot be read, and reads it again when asked", async () => {
    let failing = true;
    const { controlPlane } = deployHost({
      handlers: (own) => ({
        listNeedOfferings: (request) => {
          if (failing) throw new Refusal("internal_error", "the store is away");
          return own.listNeedOfferings!(request);
        },
      }),
    });
    open(controlPlane);
    expect((await screen.findByRole("alert")).textContent).toContain("the store is away");
    failing = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText(/No need offerings yet/)).toBeTruthy();
  });

  it("shows further pages when asked", async () => {
    const { controlPlane, app, register } = deployHost();
    for (let n = 0; n < 51; n++) await register(`db-${n}`, app(`db-${n}`, true).environment.id);
    open(controlPlane);
    fireEvent.click(await screen.findByRole("button", { name: "Show more offerings" }));
    expect(await row("db-50")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Show more offerings" })).toBeNull();
  });

  it("shows the offerings of the server chosen", async () => {
    const acme = await registered();
    const corp = deployHost({ name: "Corp" });
    await corp.register("queue", corp.app("queue", true).environment.id);
    open(acme.controlPlane, corp.controlPlane);
    await row("postgres");
    await chooseOption(screen.getByRole("combobox", { name: "Server" }), "Corp");
    expect(await row("queue")).toBeTruthy();
    expect(screen.queryByRole("listitem", { name: "Offering postgres" })).toBeNull();
  });

  it("registers the environment picked by project, app and stage, showing the host's refusal of one that is no provisioner", async () => {
    const { controlPlane, app, offerings } = deployHost();
    app("shop");
    const provisioner = app("postgres", true);
    open(controlPlane);
    fireEvent.click(await screen.findByRole("button", { name: "Register offering" }));
    await chooseOption(screen.getByRole("combobox", { name: "Project" }), "api");
    const pick = async (appName: string) => {
      await waitFor(() => expect(screen.getByRole("combobox", { name: "App" })).toBeEnabled());
      await chooseOption(screen.getByRole("combobox", { name: "App" }), appName);
      await waitFor(() => expect(screen.getByRole("combobox", { name: "Environment" })).toBeEnabled());
      await chooseOption(screen.getByRole("combobox", { name: "Environment" }), "production");
    };
    await pick("shop");
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "postgres" } });
    fireEvent.click(screen.getByRole("button", { name: "Register" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/provisioner\+http port/);

    await pick("postgres");
    fireEvent.click(screen.getByRole("button", { name: "Register" }));
    expect(await row("postgres")).toBeTruthy();
    expect((await offerings()).map(({ name, environmentId, allowedProjectIds }) => ({ name, environmentId, allowedProjectIds }))).toEqual([
      { name: "postgres", environmentId: provisioner.environment.id, allowedProjectIds: null },
    ]);
  });

  it("closes an offering to new claims, and opens it to some projects", async () => {
    const { controlPlane, project, offerings } = await registered();
    open(controlPlane);
    const offering = await row("postgres");
    const change = async (choose: () => void) => {
      fireEvent.click(within(offering).getByRole("button", { name: "Change projects of postgres" }));
      choose();
      fireEvent.click(within(offering).getByRole("button", { name: "Save projects of postgres" }));
    };
    await change(() => fireEvent.click(screen.getByRole("radio", { name: "None (closed to new claims)" })));
    await waitFor(() => expect(offering.textContent).toContain("New claimsclosed"));
    expect((await offerings())[0]!.allowedProjectIds).toEqual([]);

    await change(() => {
      fireEvent.click(screen.getByRole("radio", { name: "Some projects" }));
      fireEvent.click(screen.getByRole("checkbox", { name: "api" }));
    });
    await waitFor(() => expect(offering.textContent).toContain("Projectsapi"));
    expect((await offerings())[0]!.allowedProjectIds).toEqual([project.id]);
  });

  it("still lists an offering whose environment is gone, by ids, and fails the read on any other failure", async () => {
    let code: "internal_error" | "not_found" = "internal_error";
    const { controlPlane, offerings } = await registered({
      handlers: () => ({
        getEnvironment: () => {
          throw new Refusal(code, "the environment cannot be read");
        },
      }),
    });
    const [{ environmentId, targetId }] = await offerings();
    open(controlPlane);
    expect((await screen.findByRole("alert")).textContent).toContain("the environment cannot be read");
    expect(screen.queryByRole("listitem")).toBeNull();
    code = "not_found";
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    const facts = (await row("postgres")).querySelector("dl")!.textContent;
    expect(facts).toContain(`Environment${environmentId}`);
    expect(facts).toContain(`Target${targetId}`);
  });

  it("drops a deleted project from an offering's list, and neither widens nor empties a list of only such", async () => {
    const { controlPlane, host, project, offerings } = await registered(DELETES_PROJECTS);
    const gone = host.addProject("gone");
    const [{ id }] = await offerings();
    const allow = (allowedProjectIds: string[]) =>
      controlPlane.client.call("updateNeedOffering", { path: { offering: id }, body: { allowedProjectIds } });
    await allow([gone.id]);
    await controlPlane.client.call("deleteProject", { path: { project: gone.id } });
    open(controlPlane);
    const offering = await row("postgres");
    fireEvent.click(within(offering).getByRole("button", { name: "Change projects of postgres" }));
    expect(screen.getByText("A project no longer there is dropped when saved.")).toBeTruthy();
    const save = within(offering).getByRole("button", { name: "Save projects of postgres" });
    expect(save).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: "api" }));
    fireEvent.click(save);
    await waitFor(async () => expect((await offerings())[0]!.allowedProjectIds).toEqual([project.id]));
  });

  it("deletes an offering once confirmed", async () => {
    const { controlPlane, offerings } = await registered();
    open(controlPlane);
    fireEvent.click(await screen.findByRole("button", { name: "Delete offering postgres" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText(/No need offerings yet/)).toBeTruthy();
    expect(await offerings()).toEqual([]);
  });

  it("shows the claims that keep an offering from being deleted, as the host names them", async () => {
    const { controlPlane } = await registered({
      handlers: () => ({
        deleteNeedOffering: () => {
          throw new Refusal("need_claim_exists", "The offering holds need claims. clm_c1, clm_c2", {
            extensions: { needClaimIds: ["clm_c1", "clm_c2"] },
          });
        },
      }),
    });
    open(controlPlane);
    fireEvent.click(await screen.findByRole("button", { name: "Delete offering postgres" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    expect((await screen.findByRole("alert")).textContent).toBe("The offering holds need claims. clm_c1, clm_c2 (need_claim_exists)");
  });
});
