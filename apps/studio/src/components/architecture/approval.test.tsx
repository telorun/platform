import { act, cleanup, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { AgentProvider, approvalHash, useAgent } from "../../agent";
import { capabilities } from "../../agent/__tests__/agent-harness";
import { ownWorkspace } from "../../agent/agent-workspace";
import { AgentClient } from "../../agent/client";
import { example, exampleWorkspace, workspaceOf } from "../../test-support/architecture-examples";
import { ArchitectureTab, INITIAL_ARCHITECTURE_TAB_STATE } from "./ArchitectureTab";
import type { ArchitectureWorkspace } from "./architecture-workspace-context";
import { ProposalCard, type ProposalCardProps } from "./ProposalCard";
import { TargetHeader, type TargetHeaderProps } from "./TargetHeader";
import { useArchitectureAgent, type ArchitectureAgent } from "./use-architecture-agent";

afterEach(cleanup);
beforeEach(() => window.localStorage.clear());

const ROOMS = "apps/room-booking/architecture.desired.yaml";
const DESKS = "apps/desk-booking/architecture.desired.yaml";
const EMPLOYEES = "libs/employees/architecture.desired.yaml";

/** What was sent, put into the composer, discarded and opened. */
function recording(blocked: string | null = null) {
  const sent: string[] = [];
  const asked: string[] = [];
  const discarded: string[] = [];
  const opened: string[] = [];
  const agent: ArchitectureAgent = { blocked, send: (text) => sent.push(text), ask: (text) => asked.push(text) };
  return { agent, sent, asked, discarded, opened };
}

async function setUp(files: Record<string, string> = exampleWorkspace()) {
  const { adapter, changes } = await workspaceOf(files);
  const log = recording();
  const workspace: ArchitectureWorkspace = {
    rootDir: "/workspace",
    readFile: (path) => adapter.readFile(path),
    readBytes: (path) => adapter.readBytes(path),
    listDir: (path) => adapter.listDir(path),
    changes,
    openFile: (path) => log.opened.push(path),
    flushPending: async () => undefined,
    discard: async (path) => {
      log.discarded.push(path);
    },
    discardBlocked: null,
  };
  const hashOf = async (path: string) => approvalHash(await adapter.readBytes(`/workspace/${path}`));
  return { ...log, adapter, workspace, hashOf };
}

const header = (props: Partial<TargetHeaderProps> & Pick<TargetHeaderProps, "workspace">) => (
  <TargetHeader
    target={{ filePath: `/workspace/${ROOMS}`, text: "", parses: true, flush: async () => undefined }}
    changed
    approved={new Set()}
    agent={null}
    {...props}
  />
);

describe("the header of a target's tab", () => {
  it("says how the target stands in the open conversation", async () => {
    const { workspace, hashOf } = await setUp();
    const view = render(header({ workspace }));
    expect(await screen.findByText("Waiting for approval")).toBeInTheDocument();
    // A proposal of another or a deleted conversation.
    view.rerender(header({ workspace, changed: false }));
    expect(screen.getByText("Not built yet")).toBeInTheDocument();
    view.rerender(header({ workspace, approved: new Set([await hashOf(ROOMS)]) }));
    expect(screen.queryByText("Not built yet")).not.toBeInTheDocument();
    expect(screen.queryByText("Waiting for approval")).not.toBeInTheDocument();
  });

  it("writes a pending edit and then approves the bytes the file holds", async () => {
    const user = userEvent.setup();
    const { workspace, adapter, agent, sent, hashOf } = await setUp();
    function Tab() {
      const [state, setState] = useState({ ...INITIAL_ARCHITECTURE_TAB_STATE, view: "source" as const });
      return (
        <ArchitectureTab
          filePath={`/workspace/${ROOMS}`}
          {...workspace}
          saveFile={(path, text) => adapter.writeFile(path, text)}
          readOnly={false}
          state={state}
          onStateChange={(next) => setState(next as typeof state)}
          onOpenFile={() => undefined}
          sourceEditor={({ text, onChange }) => (
            <textarea aria-label="Source" value={text} onChange={(event) => onChange(event.target.value)} />
          )}
          renderTargetHeader={(target) => header({ workspace, agent, target })}
        />
      );
    }
    render(<Tab />);
    await user.type(await screen.findByRole("textbox", { name: "Source" }), "# mine\n");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(await adapter.readFile(`/workspace/${ROOMS}`)).toBe(`${example(`workspace/${ROOMS}`)}# mine\n`);
    expect(sent).toEqual([`Approve architecture ${await hashOf(ROOMS)}`]);
  });

  it("approves nothing where the file changed under an edit that could not be saved", async () => {
    const user = userEvent.setup();
    const { workspace, adapter, agent, sent } = await setUp();
    let flushTab: () => Promise<void> = async () => undefined;
    render(
      <>
        <ArchitectureTab
          filePath={`/workspace/${ROOMS}`}
          {...workspace}
          saveFile={async () => {
            throw new Error("Editing is paused.");
          }}
          readOnly={false}
          state={{ ...INITIAL_ARCHITECTURE_TAB_STATE, view: "source" }}
          onStateChange={() => undefined}
          onOpenFile={() => undefined}
          sourceEditor={({ text, onChange }) => (
            <textarea aria-label="Source" value={text} onChange={(event) => onChange(event.target.value)} />
          )}
          registerFlush={(flush) => {
            flushTab = flush;
            return () => undefined;
          }}
        />
        <ProposalCard
          targets={[`/workspace/${ROOMS}`]}
          approved={new Set()}
          agent={agent}
          workspace={{ ...workspace, flushPending: () => flushTab() }}
        />
      </>,
    );
    await user.type(await screen.findByRole("textbox", { name: "Source" }), "# mine\n");
    await screen.findByText("Editing is paused.");

    const proposed = `${example(`workspace/${ROOMS}`)}# the agent's\n`;
    await act(() => adapter.writeFile(`/workspace/${ROOMS}`, proposed));
    const card = await screen.findByRole("region", { name: "Proposed architecture" });
    await user.click(within(card).getByRole("button", { name: "Approve" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent("This file was changed");
    expect(sent).toEqual([]);
    expect(await adapter.readFile(`/workspace/${ROOMS}`)).toBe(proposed);
  });

  it("disables Approve where the file does not parse, and while a message cannot be sent", async () => {
    const { workspace } = await setUp();
    const target = { filePath: `/workspace/${ROOMS}`, text: "a: [", parses: false, flush: async () => undefined };
    const view = render(header({ workspace, agent: recording().agent, target }));
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    view.rerender(header({ workspace, agent: recording("Wait for the running turn to finish.").agent }));
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
  });

  it("asks for changes through the composer and discards the target alone", async () => {
    const user = userEvent.setup();
    const { workspace, agent, asked, sent, discarded } = await setUp();
    render(header({ workspace, agent }));
    await user.click(screen.getByRole("button", { name: "Request changes" }));
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(asked).toEqual([`Change the proposed architecture in \`${ROOMS}\`: `]);
    await waitFor(() => expect(discarded).toEqual([`/workspace/${ROOMS}`]));
    expect(sent).toEqual([]);
  });
});

describe("what an agent's features offer", () => {
  it("offers no approval, changes or refresh of an agent that keeps no architecture files", async () => {
    const agentServing = (features: string[]) => {
      // The session's own door to its agent.
      const answer = capabilities({ features }) as { body: unknown };
      const fetch = async () => new Response(JSON.stringify(answer.body), { status: 200 });
      return {
        sessionId: "s",
        baseUrl: `http://${features.length}.agent.test`,
        fetch: fetch as typeof globalThis.fetch,
        workspace: ownWorkspace(new AgentClient("http://agent.test")),
      };
    };
    const view = renderHook(() => ({ agent: useAgent(), architecture: useArchitectureAgent() }), {
      wrapper: ({ children }: { children: ReactNode }) => <AgentProvider>{children}</AgentProvider>,
    });
    const serve = (features: string[]) =>
      act(() => {
        view.result.current.agent.setPanelAvailable(true);
        view.result.current.agent.setSessionAgent({ kind: "ready", agent: agentServing(features) });
      });

    serve(["turn-summary"]);
    await waitFor(() => expect(view.result.current.agent.identity?.state).toBe("known"));
    expect(view.result.current.architecture).toBeNull();
    serve(["turn-summary", "architecture"]);
    await waitFor(() => expect(view.result.current.architecture).not.toBeNull());
    // With no workspace open nothing can be sent, and that is not passed over.
    expect(() => view.result.current.architecture!.send("x")).toThrow("The message was not sent.");

    const { workspace } = await setUp();
    render(header({ workspace, agent: null }));
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Request changes" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Discard" })).toBeEnabled();
  });
});

describe("the proposal card", () => {
  const card = (props: Pick<ProposalCardProps, "workspace" | "targets"> & Partial<ProposalCardProps>) => (
    <ProposalCard approved={new Set()} agent={null} {...props} />
  );
  const shown = () => screen.getAllByRole("article").map((article) => article.getAttribute("aria-label"));

  it("holds every target still waiting and approves them with one line", async () => {
    const user = userEvent.setup();
    const { workspace, agent, sent, hashOf } = await setUp();
    // A revised proposal wrote the library alone; the application still waits.
    const targets = [`/workspace/${DESKS}`, `/workspace/${EMPLOYEES}`];
    const view = render(card({ workspace, targets, agent }));
    await screen.findByRole("region", { name: "Proposed architecture" });
    expect(shown()).toEqual(["Employees", "Desk booking"]);
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent).toEqual([`Approve architecture ${await hashOf(EMPLOYEES)} ${await hashOf(DESKS)}`]);

    // Approved from its own tab, so no longer on the card.
    view.rerender(card({ workspace, targets, agent, approved: new Set([await hashOf(EMPLOYEES)]) }));
    expect(shown()).toEqual(["Desk booking"]);
  });

  it("says which new rules have no examples, and what approving a kind in code covers", async () => {
    const user = userEvent.setup();
    const current = example("workspace/libs/vat/architecture.yaml");
    const { workspace, agent, asked } = await setUp({
      "libs/vat/architecture.yaml": current,
      "libs/vat/architecture.desired.yaml": `${current}      newRule: { statement: A new rule., appliesTo: [addTax], otherwise: Refused. }\n`,
      "libs/geo/architecture.desired.yaml": example("workspace/libs/geo-distance/architecture.desired.yaml"),
    });
    render(
      card({
        workspace,
        agent,
        targets: ["/workspace/libs/vat/architecture.desired.yaml", "/workspace/libs/geo/architecture.desired.yaml"],
      }),
    );
    const vat = await screen.findByRole("article", { name: "Vat" });
    // The rule that was there has no examples either, and is not new.
    expect(within(vat).getAllByRole("listitem")).toHaveLength(2);
    expect(within(vat).getAllByText("No examples.")).toHaveLength(1);
    const geo = screen.getByRole("article", { name: "Geo distance" });
    expect(within(geo).getByText(/is written in code:.*Approving covers it and its test code\./)).toBeInTheDocument();

    await user.click(within(vat).getByRole("button", { name: "Request changes to New rule" }));
    expect(asked).toEqual(['Change the rule "A new rule": ']);
  });

  it("opens a target's tab by the path the explorer opens it by, and draws nothing once it is gone", async () => {
    const user = userEvent.setup();
    const { workspace, adapter, opened } = await setUp();
    render(card({ workspace, targets: [`/workspace/${ROOMS}`] }));
    await user.click(await screen.findByRole("button", { name: ROOMS }));
    expect(opened).toEqual([`/workspace/${ROOMS}`]);
    await adapter.delete(`/workspace/${ROOMS}`);
    await waitFor(() => expect(screen.queryByRole("article")).not.toBeInTheDocument());
  });
});
