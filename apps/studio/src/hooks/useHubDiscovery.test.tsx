import { act, renderHook } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { announcing, discoveryUrl, stubNetwork } from "../__fixtures__/mock-hub";
import type { AppSettings, EditorState } from "../model";
import { saveSettings } from "../storage";
import { useEditorPersistence } from "./useEditorPersistence";
import { useHubDiscovery } from "./useHubDiscovery";

beforeEach(() => window.localStorage.clear());

it("asks the stored hub on page load, under its path, and a changed one when the setting changes", () => {
  const first = discoveryUrl("http://hub.test/prefix");
  const second = discoveryUrl("http://other.test");
  const network = stubNetwork({ [first]: announcing(), [second]: announcing() });
  saveSettings({ hubUrl: "http://hub.test/prefix/" } as AppSettings);

  const { result } = renderHook(() => {
    const persisted = useEditorPersistence({} as EditorState, {} as AppSettings);
    useHubDiscovery(persisted.settings.hubUrl);
    return persisted;
  });
  expect(network.asked()).toEqual([first]);
  expect(network.fetchMock.mock.calls[0]![1]).toMatchObject({ credentials: "omit" });

  act(() => result.current.setSettings((s) => ({ ...s, hubUrl: "http://other.test" })));
  expect(network.asked()).toEqual([first, second]);
  vi.unstubAllGlobals();
});
