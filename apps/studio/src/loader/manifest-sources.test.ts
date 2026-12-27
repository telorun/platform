import { beforeEach, expect, it, vi } from "vitest";
import { announcing, answering, discoveryUrl, stubNetwork } from "../__fixtures__/mock-hub";
import { createManifestSources, loadWorkspace } from "../loader";
import type { AppSettings } from "../model";
import { LocalStorageAdapter } from "./adapters/local-storage";

beforeEach(() => window.localStorage.clear());

it("loads an oci:// import from the cache the configured hub announces", async () => {
  const ref = "oci://ghcr.io/acme/lib@1.0.0";
  stubNetwork({
    [discoveryUrl("https://editor.hub.test")]: announcing("https://a.test/"),
    "https://a.test/oci/ghcr.io/acme/lib/1.0.0/telo.yaml": answering(
      "kind: Telo.Library\nmetadata:\n  name: Lib\n",
    ),
  });
  const adapter = new LocalStorageAdapter("/ws");
  await adapter.writeFile(
    "/ws/app/telo.yaml",
    `kind: Telo.Application\nmetadata:\n  name: Shop\nimports:\n  Lib: ${ref}\n`,
  );
  const sources = createManifestSources({ hubUrl: "https://editor.hub.test/" } as AppSettings);
  const workspace = await loadWorkspace("/ws", adapter, adapter, sources);
  expect(workspace.modules.get(ref)?.metadata.name).toBe("Lib");
  vi.unstubAllGlobals();
});
