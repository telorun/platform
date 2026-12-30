import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { readArchitecture } from "../../architecture/read-architecture";
import { workspaceLinks, workspaceModules, type ManifestModule } from "../../architecture/workspace-map";
import { example } from "../../test-support/architecture-examples";
import { ArchitectureSection } from "./ArchitectureSection";

afterEach(cleanup);

const manifest = (directory: string, name: string): ManifestModule => ({
  directory,
  name,
  type: "application",
  imports: [],
});

function section(manifests: ManifestModule[], targets: string[] = []) {
  const reads = new Map(
    targets.map((path) => [path, readArchitecture(example(`workspace/${path}`))] as const),
  );
  const modules = workspaceModules(manifests, reads);
  const sent: string[] = [];
  const opened: string[] = [];
  const view = (agent: boolean) => (
    <ArchitectureSection
      rootDir="/workspace"
      modules={modules}
      graph={workspaceLinks(modules, manifests)}
      error={null}
      activeTabId={null}
      mapActive={false}
      agent={agent ? { blocked: null, send: (text) => sent.push(text), ask: () => undefined } : null}
      onOpenFile={(path) => opened.push(path)}
      onOpenMap={() => undefined}
    />
  );
  return { view, sent, opened };
}

describe("the Architecture section", () => {
  it("has one row and no map for an application with a test suite", () => {
    const { view } = section([manifest("", "Shop"), manifest("tests", "ShopSuite")]);
    render(view(true));
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Workspace map" })).not.toBeInTheDocument();
  });

  it("says so where a refresh could not be sent", async () => {
    const user = userEvent.setup();
    const manifests = [manifest("apps/shop", "Shop")];
    const modules = workspaceModules(manifests, new Map());
    const send = () => {
      throw new Error("The message was not sent.");
    };
    render(
      <ArchitectureSection
        rootDir="/workspace"
        modules={modules}
        graph={workspaceLinks(modules, manifests)}
        error={null}
        activeTabId={null}
        mapActive={false}
        agent={{ blocked: null, send, ask: () => undefined }}
        onOpenFile={() => undefined}
        onOpenMap={() => undefined}
      />,
    );
    await user.click(screen.getByRole("button", { name: "Refresh Shop" }));
    expect(screen.getByRole("alert")).toHaveTextContent("The message was not sent.");
  });

  it("opens a row's target, and refreshes only where there is none", async () => {
    const user = userEvent.setup();
    const { view, sent, opened } = section(
      [manifest("apps/room-booking", "RoomBooking"), manifest("apps/shop", "Shop")],
      ["apps/room-booking/architecture.desired.yaml"],
    );
    const rendered = render(view(true));
    expect(screen.getByRole("button", { name: "Workspace map" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "RoomBooking" }));
    // With neither file the row opens the module.
    await user.click(screen.getByRole("button", { name: /^Shop Not described/ }));
    expect(opened).toEqual([
      "/workspace/apps/room-booking/architecture.desired.yaml",
      "/workspace/apps/shop/telo.yaml",
    ]);

    expect(screen.getByRole("button", { name: "Refresh RoomBooking" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Refresh Shop" }));
    expect(sent).toEqual([
      "Refresh the architecture of the module in `apps/shop`: bring its `architecture.yaml` up to date with its manifests.",
    ]);

    rendered.rerender(view(false));
    expect(screen.queryByRole("button", { name: /^Refresh/ })).not.toBeInTheDocument();
  });
});
