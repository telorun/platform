import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { FileNode } from "../../loader/file-tree";
import { exampleWorkspace, workspaceOf } from "../../test-support/architecture-examples";
import { useWorkspaceArchitecture } from "./use-workspace-architecture";

afterEach(cleanup);

describe("the workspace's architecture files", () => {
  it("are read again only for a write that reaches one", async () => {
    const path = "libs/vat/architecture.yaml";
    const { adapter, changes } = await workspaceOf({ [path]: exampleWorkspace()[path] });
    const file = `/workspace/${path}`;
    const fileTree: FileNode[] = [{ name: "architecture.yaml", path: file, isDirectory: false }];
    let reads = 0;
    const access = {
      readFile: (read: string) => {
        reads += 1;
        return adapter.readFile(read);
      },
      listDir: (directory: string) => adapter.listDir(directory),
      changes,
    };
    renderHook(() => useWorkspaceArchitecture(null, fileTree, access));
    await waitFor(() => expect(reads).toBe(1));

    await act(() => adapter.writeFile("/workspace/libs/vat/telo.yaml", "kind: Telo.Library\n"));
    await act(() => adapter.writeFile("/workspace/libs/vatican/notes.md", "x"));
    expect(reads).toBe(1);
    await act(() => adapter.writeFile(file, exampleWorkspace()[path]));
    await waitFor(() => expect(reads).toBe(2));
    // A directory above the file, as a rename or a delete of it publishes.
    await act(async () => changes.publish({ kind: "paths", paths: ["/workspace/libs"] }));
    await waitFor(() => expect(reads).toBe(3));
    await act(async () => changes.publish({ kind: "workspace" }));
    await waitFor(() => expect(reads).toBe(4));
  });
});
