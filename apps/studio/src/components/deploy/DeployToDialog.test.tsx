import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import type { DeployHosts } from "../../deploy/control-planes";
import type { DeployContext } from "../../deploy/use-deploy-dialog";
import { chooseOption, optionNames } from "../../test-support/choice-select";
import { fileMapAdapter } from "../../test-support/file-map-adapter";
import { deployHost, type DeployHostOptions } from "./__fixtures__/deploy-host";
import { DeployToDialog } from "./DeployToDialog";

afterEach(() => cleanup());

const FEATURES = ["apps.create", "archives", "events", "projects.create", "promote"];

/** The dialog over a workspace whose marker names the host's project. `dialog()` hands over another context object
 *  each time, as the editor does at every render. */
function setup(handlers?: DeployHostOptions["handlers"]) {
  const fixture = deployHost({ features: FEATURES, versionTypes: ["source"], handlers });
  const adapter = fileMapAdapter({
    "/work/telo.yaml": "kind: Telo.Application\nmetadata:\n  name: MyTodo\n",
    "/work/telo-workspace.yaml": `deploy:\n  controlPlane: ${fixture.controlPlane.address}\n  project: ${fixture.project.id}\n`,
  });
  const hosts: DeployHosts = { controlPlanes: [fixture.controlPlane], offeringHosts: [], withoutAccess: [], failures: [], checking: false };
  const dialog = () => {
    const context: DeployContext = {
      application: { name: "MyTodo", manifestPath: "/work/telo.yaml" },
      workspace: { rootDir: "/work", modules: new Map(), documents: new Map(), importGraph: new Map(), importedBy: new Map(), resourceDocIndex: new Map() },
      rootDir: "/work",
      storage: "browser",
      adapter: () => adapter,
      editedTelo: "0.152.2",
    };
    return <DeployToDialog context={context} hosts={hosts} open onOpenChange={() => undefined} onOpenDeployments={() => undefined} />;
  };
  return { ...fixture, dialog };
}

/** The environment's select, which nothing names: found by what it shows. */
const environmentSelect = async () => (await screen.findByText(/^default stage — /)).closest("button")!;

async function deploy() {
  const button = screen.getByRole("button", { name: "Deploy" });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
}

it("keeps what it read of the last stage while the next is read, and deploys only what was read", async () => {
  let answer = Promise.withResolvers<void>();
  const { dialog } = setup((own) => ({
    getProject: async (request) => {
      await answer.promise;
      return own.getProject!(request);
    },
  }));
  render(dialog());

  expect(await screen.findByText("Reading what is there…")).toBeInTheDocument();
  await act(async () => answer.resolve());
  await chooseOption(await environmentSelect(), "Another server or stage…");
  const button = screen.getByRole("button", { name: "Deploy" });
  await waitFor(() => expect(button).toBeEnabled());

  answer = Promise.withResolvers<void>();
  fireEvent.change(screen.getByLabelText("Stage"), { target: { value: "p" } });
  const plan = screen.getByTestId("deploy-plan");
  await waitFor(() => expect(plan).toHaveAttribute("aria-busy", "true"));
  expect(plan).toHaveClass("opacity-60");
  expect(plan).toHaveTextContent("Creates app 'my-todo'.");
  expect(screen.queryByText("Reading what is there…")).toBeNull();
  expect(button).toBeDisabled();

  await act(async () => answer.resolve());
  await waitFor(() => expect(plan).toHaveTextContent("Creates stage 'p', app 'my-todo'."));
  expect(plan).toHaveAttribute("aria-busy", "false");
  expect(button).toBeEnabled();
});

it("offers the default stage apart from a stage called default", async () => {
  const { dialog, host, project, stage } = setup();
  host.addStage(project, "default", stage.placement);
  render(dialog());
  const environment = await environmentSelect();
  await waitFor(async () =>
    expect(await optionNames(environment)).toEqual([
      "default stage — https://acme.test",
      "production — https://acme.test",
      "default — https://acme.test",
      "Another server or stage…",
    ]),
  );
});

it("keeps a running deploy's progress as the editor renders again", async () => {
  const held = Promise.withResolvers<void>();
  const { dialog } = setup((own) => ({
    headArchive: async (request) => {
      await held.promise;
      return own.headArchive!(request);
    },
  }));
  const { rerender } = render(dialog());
  await deploy();
  await waitFor(() => expect(screen.getByTestId("deploy-progress")).toHaveTextContent("created app my-todo"));

  await act(async () => rerender(dialog()));
  expect(screen.getByTestId("deploy-progress")).toHaveTextContent("created app my-todo");
  expect(screen.getByRole("button", { name: "Stop following" })).toBeInTheDocument();
});

/** A dialog whose deploy fails with `error`, followed to its end. It deploys what another stage runs, which uploads
 *  nothing: the host checks an upload with `Blob.stream`, which jsdom's `Blob` lacks. */
async function failedDeploy(error: { code: string; message: string; diagnostics: { message: string }[] | null }) {
  const fixture = setup((own) => ({
    streamDeploymentEvents: (request) => {
      Object.assign(fixture.host.deployments.get(request.parameters.deployment!)!, {
        status: "failed",
        finishedAt: fixture.host.at(),
        error: { ...error, detail: "Error: DATABASE_URL is not set" },
      });
      return own.streamDeploymentEvents!(request);
    },
  }));
  const { host, project, stage } = fixture;
  const staging = host.addStage(project, "staging", stage.placement);
  const app = host.addApp(project, "my-todo", { type: "workspace", name: "MyTodo", path: null });
  const running = host.deploy(host.environmentOf(app.id, staging.id)!, host.callers.get(host.token)!, {
    trigger: "deploy",
    version: { type: "archive", digest: `sha256:${"0".repeat(64)}` },
    runtime: host.runtimeOf("0.152.2"),
  });
  host.step(running);
  host.step(running);
  render(fixture.dialog());
  await environmentSelect();
  await chooseOption(screen.getByText("This workspace").closest("button")!, "What staging runs");
  await deploy();
  expect(await screen.findByText(`The deployment failed: ${error.message} (${error.code})`)).toBeInTheDocument();
}

it("shows what an app that exits wrote last", async () => {
  await failedDeploy({ code: "rollout_failed", message: "The app's instances keep exiting (exit code 1).", diagnostics: null });
  expect(screen.getByLabelText("Failure detail")).toHaveTextContent("Error: DATABASE_URL is not set");
});

it("shows no detail beside diagnostics, whose first it repeats", async () => {
  await failedDeploy({ code: "preparation_failed", message: "The source does not build.", diagnostics: [{ message: "DATABASE_URL is not set" }] });
  expect(screen.queryByLabelText("Failure detail")).toBeNull();
});
