import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { readArchitecture } from "../../architecture/read-architecture";
import { labelOf } from "../../architecture/labels";
import { example, exampleWorkspace, workspaceOf } from "../../test-support/architecture-examples";
import type { SourceEditorProps } from "./ArchitectureSourceEditor";
import {
  ArchitectureTab,
  INITIAL_ARCHITECTURE_TAB_STATE,
  type ArchitectureTabProps,
  type TargetFile,
} from "./ArchitectureTab";

afterEach(cleanup);
beforeEach(() => window.localStorage.clear());

/** A source editor over a text area: Monaco needs a browser. */
function TextArea({ text, onChange, reveal }: SourceEditorProps) {
  return (
    <>
      <textarea aria-label="Architecture source" value={text} onChange={(event) => onChange(event.target.value)} />
      {reveal && <p>{`Revealed line ${reveal.line}, column ${reveal.column}`}</p>}
    </>
  );
}

type Workspace = Awaited<ReturnType<typeof workspaceOf>>;

function Tab({
  workspace: { adapter, changes },
  path,
  ...rest
}: { workspace: Workspace; path: string } & Partial<ArchitectureTabProps>) {
  const [state, setState] = useState(INITIAL_ARCHITECTURE_TAB_STATE);
  const [access] = useState(() => ({
    readFile: (file: string) => adapter.readFile(file),
    listDir: (directory: string) => adapter.listDir(directory),
    saveFile: (file: string, text: string) => adapter.writeFile(file, text),
  }));
  return (
    <ArchitectureTab
      filePath={`/workspace/${path}`}
      {...access}
      changes={changes}
      readOnly={false}
      state={state}
      onStateChange={setState}
      onOpenFile={() => undefined}
      sourceEditor={TextArea}
      {...rest}
    />
  );
}

const rules = () => screen.getByRole("region", { name: "Rules" });

describe("the tab of an architecture file", () => {
  it.each(Object.keys(exampleWorkspace()))("draws %s", async (path) => {
    const files = exampleWorkspace();
    render(<Tab workspace={await workspaceOf(files)} path={path} />);
    const read = readArchitecture(files[path]);
    if (!read.ok) throw new Error(read.message);
    const { name, contexts } = read.architecture;

    expect(await screen.findByRole("heading", { level: 2, name: labelOf(name!) })).toBeInTheDocument();
    if (contexts.length === 1) {
      for (const rule of contexts[0].lists.rules) {
        expect(within(rules()).getByRole("button", { name: new RegExp(labelOf(rule.name)) })).toBeInTheDocument();
      }
      return;
    }
    for (const context of contexts) {
      expect(screen.getByRole("button", { name: new RegExp(`^${labelOf(context.name)}`) })).toBeInTheDocument();
    }
  });

  it("opens a part and marks what a selected rule applies to", async () => {
    const user = userEvent.setup();
    render(
      <Tab
        workspace={await workspaceOf(exampleWorkspace())}
        path="apps/room-booking/architecture.desired.yaml"
      />,
    );
    await user.click(await screen.findByRole("button", { name: /^Bookings/ }));
    expect(within(rules()).getAllByRole("button")).toHaveLength(9);

    await user.click(within(rules()).getByRole("button", { name: /^No overlap/ }));
    expect(within(rules()).getByText("Oak is booked 09:00 to 10:00, and 09:45 to 10:15 is refused.")).toBeInTheDocument();
    const done = screen.getByRole("region", { name: "What can be done" });
    const applied = within(done).getByText("The rule applies here").closest("li")!;
    expect(within(applied).getByRole("heading", { name: "Book room" })).toBeInTheDocument();
    expect(screen.getAllByText("The rule applies here")).toHaveLength(1);
  });

  it("shows a target against what is built, a rename included", async () => {
    render(<Tab workspace={await workspaceOf(exampleWorkspace())} path="libs/vat/architecture.desired.yaml" />);
    expect(await screen.findByText("Against what is built: 2 renamed.")).toBeInTheDocument();
    expect(screen.getByText("Was “Add tax”.")).toBeInTheDocument();
    expect(screen.getByText("Changed here: Statement, Otherwise, Examples.")).toBeInTheDocument();
    expect(screen.queryByText("Removed")).not.toBeInTheDocument();
  });

  it("says a target with nothing built beside it is new, and marks nothing as differing", async () => {
    render(<Tab workspace={await workspaceOf(exampleWorkspace())} path="libs/money/architecture.desired.yaml" />);
    expect(await screen.findByText("New: nothing is built yet to compare with.")).toBeInTheDocument();
    expect(screen.queryByText("Added")).not.toBeInTheDocument();
  });

  it("links the built file to its target", async () => {
    const opened: string[] = [];
    const user = userEvent.setup();
    render(
      <Tab
        workspace={await workspaceOf(exampleWorkspace())}
        path="libs/vat/architecture.yaml"
        onOpenFile={(path) => opened.push(path)}
      />,
    );
    await user.click(await screen.findByRole("button", { name: "Show what is proposed" }));
    expect(opened).toEqual(["/workspace/libs/vat/architecture.desired.yaml"]);
  });

  it("opens another module from its box", async () => {
    const opened: string[] = [];
    const user = userEvent.setup();
    render(
      <Tab
        workspace={await workspaceOf(exampleWorkspace())}
        path="apps/desk-booking/architecture.desired.yaml"
        onOpenFile={(path) => opened.push(path)}
      />,
    );
    // Its one part opens at once, so the other module stands among its imports.
    await user.click(await screen.findByRole("button", { name: "Open Employees" }));
    await user.click(screen.getByRole("button", { name: "Open Room booking" }));
    expect(opened).toEqual([
      "/workspace/libs/employees/architecture.desired.yaml",
      "/workspace/apps/room-booking/architecture.desired.yaml",
    ]);
  });

  it("draws an edit of the source before it is saved, and names where it stops parsing", async () => {
    const user = userEvent.setup();
    const workspace = await workspaceOf(exampleWorkspace());
    render(<Tab workspace={workspace} path="libs/vat/architecture.yaml" />);
    await screen.findByRole("region", { name: "Rules" });

    await user.click(screen.getByRole("tab", { name: "Source" }));
    const source = screen.getByRole("textbox", { name: "Architecture source" });
    const text = example("workspace/libs/vat/architecture.yaml");
    await user.clear(source);
    await user.click(source);
    await user.paste(text.replace("whose rate is known", "with a published rate"));
    await user.click(screen.getByRole("tab", { name: "Architecture" }));
    expect(within(rules()).getByText("Tax is only added for a country with a published rate.")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "Source" }));
    await user.clear(source);
    await user.click(source);
    await user.paste("name: Vat\ncontexts: {\n");
    await user.click(screen.getByRole("tab", { name: "Architecture" }));
    expect(screen.getByText("This file does not parse")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show in Source" }));
    expect(screen.getByText("Revealed line 3, column 1")).toBeInTheDocument();
  });

  it("reads again what another writer writes, the rule's test included", async () => {
    const workspace = await workspaceOf(exampleWorkspace());
    render(<Tab workspace={workspace} path="libs/vat/architecture.yaml" />);
    // Its test is listed and absent.
    expect(await screen.findByText("There is no file tests/prices.yaml.")).toBeInTheDocument();

    await workspace.adapter.writeFile("/workspace/libs/vat/tests/prices.yaml", "kind: Telo.Application\n");
    await waitFor(() => expect(screen.queryByText("Not tested")).not.toBeInTheDocument());

    await workspace.adapter.writeFile(
      "/workspace/libs/vat/architecture.yaml",
      example("workspace/libs/vat/architecture.yaml").replace("whose rate is known", "that is on the list"),
    );
    expect(await screen.findByText("Tax is only added for a country that is on the list.")).toBeInTheDocument();
  });

  it("writes a pending edit when what stands above a target asks for it", async () => {
    const user = userEvent.setup();
    const workspace = await workspaceOf(exampleWorkspace());
    let target: TargetFile | undefined;
    render(
      <Tab
        workspace={workspace}
        path="libs/money/architecture.desired.yaml"
        renderTargetHeader={(file) => {
          target = file;
          return <p>Above the target</p>;
        }}
      />,
    );
    await screen.findByText("Above the target");
    await user.click(screen.getByRole("tab", { name: "Source" }));
    await user.type(screen.getByRole("textbox", { name: "Architecture source" }), "# seen\n");
    expect(target?.text).toContain("# seen");
    await target!.flush();
    expect(await workspace.adapter.readFile("/workspace/libs/money/architecture.desired.yaml")).toBe(target!.text);
  });
});
