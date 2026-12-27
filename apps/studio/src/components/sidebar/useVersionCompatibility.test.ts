import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  announcing,
  answering,
  discoveryUrl,
  stubNetwork,
  storeAnnouncement,
  unreachable,
} from "../../__fixtures__/mock-hub";
import { hubManifestCaches } from "../../hub-discovery";
import { useVersionCompatibility } from "./useVersionCompatibility";

const BASE = "oci://ghcr.io/acme/lib";
const PATH = "oci/ghcr.io/acme/lib/1.0.0/telo.yaml";

beforeEach(() => {
  window.localStorage.clear();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});
afterEach(() => vi.unstubAllGlobals());

it.each([
  ["not found in every cache", ["https://a.test/", "https://b.test/"], answering("", 404)],
  ["an empty list", [], answering("", 404)],
  ["a transport error", ["https://a.test/"], unreachable],
  ["a 5xx", ["https://a.test/"], answering("", 503)],
])("reads not known for %s, and keeps no such reading", async (name, caches, route) => {
  const hub = `https://${name.replaceAll(" ", "-")}.hub.test`;
  storeAnnouncement(hub, ...caches);
  const network = stubNetwork({ [discoveryUrl(hub)]: announcing(...caches), [`https://a.test/${PATH}`]: route });
  const { result } = renderHook(() => useVersionCompatibility(hub));
  await expect(result.current(BASE, "1.0.0")).resolves.toEqual({ compatibility: "unknown" });

  network.routes[discoveryUrl(hub)] = announcing("https://c.test/");
  network.routes[`https://c.test/${PATH}`] = answering("kind: Telo.Library\nmetadata:\n  name: Lib\n");
  hubManifestCaches.refresh(hub);
  await vi.waitFor(async () =>
    expect(await result.current(BASE, "1.0.0")).toEqual({ compatibility: "yes" }),
  );
});
