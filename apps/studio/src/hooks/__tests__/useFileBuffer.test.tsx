import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { createWorkspaceChanges } from "../../loader/observed-workspace-adapter";
import { useFileBuffer } from "../useFileBuffer";

afterEach(cleanup);

const PATH = "/workspace/architecture.desired.yaml";

/** A file whose saves are refused while `refusal` holds. */
function setUp() {
  const file = { stored: "stored", refusal: null as string | null, reads: 0 };
  const changes = createWorkspaceChanges();
  const readFile = async () => {
    file.reads += 1;
    return file.stored;
  };
  const saveFile = async (_path: string, text: string) => {
    if (file.refusal) throw new Error(file.refusal);
    file.stored = text;
  };
  const view = renderHook(() => useFileBuffer(PATH, readFile, saveFile, { changes }));
  return { file, changes, view };
}

describe("a file held for editing", () => {
  it("keeps an edit whose save was refused, and writes it at the next flush", async () => {
    const { file, view } = setUp();
    await waitFor(() => expect(view.result.current.text).toBe("stored"));

    file.refusal = "Editing is paused.";
    act(() => view.result.current.change("mine"));
    await waitFor(() => expect(view.result.current.error).toBe("Editing is paused."));

    file.refusal = null;
    await act(() => view.result.current.flush());
    expect(file.stored).toBe("mine");
    expect(view.result.current).toMatchObject({ text: "mine", error: null });
  });

  it.each(["was refused", "is still waiting"])(
    "writes nothing over another writer's text where the edit's save %s",
    async (save) => {
      const { file, changes, view } = setUp();
      await waitFor(() => expect(view.result.current.text).toBe("stored"));

      if (save === "was refused") {
        file.refusal = "Editing is paused.";
        act(() => view.result.current.change("mine"));
        await waitFor(() => expect(view.result.current.error).toBe("Editing is paused."));
        file.refusal = null;
      } else {
        act(() => view.result.current.change("mine"));
      }
      file.stored = "theirs";
      await act(async () => changes.publish({ kind: "paths", paths: [PATH] }));
      const overtaken =
        "This file was changed while your edit could not be saved. Copy your edit, then open the file again.";
      expect(view.result.current).toMatchObject({ text: "mine", error: overtaken });
      await act(() => expect(view.result.current.flush()).rejects.toThrow(overtaken));

      view.unmount();
      await act(async () => undefined);
      expect(file.stored).toBe("theirs");
    },
  );

  it("saves a refused edit once a change elsewhere in the workspace left its file alone", async () => {
    const { file, changes, view } = setUp();
    await waitFor(() => expect(view.result.current.text).toBe("stored"));

    file.refusal = "Editing is paused.";
    act(() => view.result.current.change("mine"));
    await waitFor(() => expect(view.result.current.error).toBe("Editing is paused."));
    file.refusal = null;
    act(() => changes.publish({ kind: "workspace" }));

    await waitFor(() => expect(file.stored).toBe("mine"));
    expect(view.result.current).toMatchObject({ text: "mine", error: null });
  });

  it("takes the change its own save announces for no one else's", async () => {
    const changes = createWorkspaceChanges();
    let stored = "stored";
    const readFile = async () => stored;
    const saveFile = async (path: string, text: string) => {
      stored = text;
      changes.publish({ kind: "paths", paths: [path] });
    };
    const view = renderHook(() => useFileBuffer(PATH, readFile, saveFile, { changes }));
    await waitFor(() => expect(view.result.current.text).toBe("stored"));

    await act(async () => {
      view.result.current.change("first");
      const first = view.result.current.flush();
      // Typed while the first save is under way.
      view.result.current.change("second");
      await first;
    });
    await act(() => view.result.current.flush());
    expect(stored).toBe("second");
  });

  it("does not write a refused edit over a newer one", async () => {
    const stored: string[] = [];
    let refuse: (reason: Error) => void = () => undefined;
    const older = new Promise<void>((_resolve, reject) => (refuse = reject));
    const readFile = async () => "stored";
    const saveFile = (_path: string, text: string) => (text === "older" ? older : Promise.resolve(void stored.push(text)));
    const view = renderHook(() => useFileBuffer(PATH, readFile, saveFile));
    await waitFor(() => expect(view.result.current.text).toBe("stored"));

    await act(async () => {
      view.result.current.change("older");
      const first = view.result.current.flush();
      view.result.current.change("newer");
      const second = view.result.current.flush();
      // Both writes are queued before the first one is refused.
      refuse(new Error("refused"));
      await expect(first).rejects.toThrow("refused");
      await second;
    });
    await act(() => view.result.current.flush());
    expect(stored).toEqual(["newer"]);
  });
});
