import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  announcing,
  answering,
  discoveryUrl,
  hanging,
  stubNetwork,
  storeAnnouncement,
  unreachable,
} from "./__fixtures__/mock-hub";
import { HubManifestCaches } from "./hub-discovery";

const HUB = "https://hub.test";
const ROUTE = discoveryUrl(HUB);
const A = "https://a.test/";
const B = "https://b.test/";

let warn: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  window.localStorage.clear();
  warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const refusalOf = (read: Promise<unknown>) =>
  read.then(
    () => {
      throw new Error("expected a refusal");
    },
    (error: Error) => error,
  );

/** A response whose body stalls until the request is aborted. */
const stalledBody = (init: RequestInit | undefined) =>
  new Response(
    new ReadableStream({
      start(controller) {
        init?.signal?.addEventListener("abort", () => controller.error(init.signal!.reason));
      },
    }),
  );

describe("a hub with nothing stored", () => {
  it.each([
    ["an unreachable hub", unreachable, "it could not be reached: Failed to fetch"],
    ["a 404", answering("", 404), "it answered 404 for /.well-known/telo-hub"],
    ["a 500", answering("", 500), "it answered 500 for /.well-known/telo-hub"],
    ["a body that is no JSON", answering("<html>"), "it answered /.well-known/telo-hub with something that is not JSON"],
    ["no manifestCaches array", answering("{}"), "its /.well-known/telo-hub document has no manifestCaches array"],
    [
      "a relative entry",
      announcing("manifests.acme.dev"),
      'entry 1 ("manifests.acme.dev") is not an absolute http or https URL',
    ],
    [
      "an ftp entry",
      announcing(A, "ftp://files.test/"),
      'entry 2 ("ftp://files.test/") is not an absolute http or https URL',
    ],
    ["an empty list", announcing(), "the hub announced an empty list"],
  ])("is refused for %s", async (_, route, reason) => {
    stubNetwork({ [ROUTE]: route });
    const error = await refusalOf(new HubManifestCaches().of(HUB));
    expect(error.message).toBe(`the hub at ${HUB} announces no manifest cache: ${reason}`);
  });

  it("words any other refusal of discover() whole, keeping it as the cause", async () => {
    stubNetwork({
      [ROUTE]: () =>
        new Response(new ReadableStream({ start: (c) => c.error(new Error("connection reset")) })),
    });
    const error = await refusalOf(new HubManifestCaches().of(HUB));
    const cause = error.cause as Error;
    expect(cause.message).toContain("connection reset");
    expect(error.message).toBe(`the hub at ${HUB} announces no manifest cache: ${cause.message}`);
  });

  it.each([
    ["its headers", hanging],
    ["its body", stalledBody],
  ])("is refused after 5 s when %s never arrive", async (_, route) => {
    vi.useFakeTimers();
    stubNetwork({ [ROUTE]: route });
    const refused = refusalOf(new HubManifestCaches().of(HUB));
    await vi.advanceTimersByTimeAsync(5_000);
    expect((await refused).message).toBe(
      `the hub at ${HUB} announces no manifest cache: it did not answer within 5 s`,
    );
  });

  it("shares one request between concurrent reads, and asks again after a refusal", async () => {
    const network = stubNetwork({ [ROUTE]: unreachable });
    const caches = new HubManifestCaches();
    await Promise.all([refusalOf(caches.of(HUB)), refusalOf(caches.of(HUB))]);
    expect(network.asked()).toEqual([ROUTE]);

    network.routes[ROUTE] = announcing(A);
    await expect(caches.of(HUB)).resolves.toEqual([A]);
  });
});

describe("a hub with a stored document", () => {
  it("answers from it while the hub is still being asked", async () => {
    storeAnnouncement(HUB, A);
    const network = stubNetwork({ [ROUTE]: hanging });
    await expect(new HubManifestCaches().of(HUB)).resolves.toEqual([A]);
    expect(network.asked()).toEqual([ROUTE]);
  });

  it("takes a new list from the re-read, and leaves it for the next page", async () => {
    storeAnnouncement(HUB, A);
    stubNetwork({ [ROUTE]: announcing("https://b.test") });
    const caches = new HubManifestCaches();
    caches.refresh(HUB);
    await vi.waitFor(async () => expect(await caches.of(HUB)).toEqual([B]));
    await expect(new HubManifestCaches().of(HUB)).resolves.toEqual([B]);
  });

  it("is emptied by a hub that announces an empty list", async () => {
    storeAnnouncement(HUB, A);
    stubNetwork({ [ROUTE]: announcing() });
    const caches = new HubManifestCaches();
    caches.refresh(HUB);
    await vi.waitFor(() =>
      expect(caches.of(HUB)).rejects.toThrow(
        `the hub at ${HUB} announces no manifest cache: the hub announced an empty list`,
      ),
    );
  });

  it.each([
    ["a 404", answering("", 404), "it answered 404 for /.well-known/telo-hub"],
    ["a malformed document", answering("{}"), "its /.well-known/telo-hub document has no manifestCaches array"],
    ["an unreachable hub", unreachable, "it could not be reached: Failed to fetch"],
  ])("keeps it on %s, with one warning", async (_, route, reason) => {
    storeAnnouncement(HUB, A);
    stubNetwork({ [ROUTE]: route });
    const caches = new HubManifestCaches();
    caches.refresh(HUB);
    await vi.waitFor(() => expect(warn).toHaveBeenCalled());
    await expect(caches.of(HUB)).resolves.toEqual([A]);
    expect(warn.mock.calls.map(([message]) => message)).toEqual([
      `the hub at ${HUB} could not be asked for its manifest caches, keeping the stored list: ${reason}`,
    ]);
  });
});
