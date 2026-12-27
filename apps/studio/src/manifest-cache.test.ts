import { IntegrityError, ManifestNotFoundError, sha256Base64Url } from "@telorun/analyzer";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { answering, discoveryUrl, stubNetwork, storeAnnouncement, unreachable } from "./__fixtures__/mock-hub";
import { HubManifestCaches } from "./hub-discovery";
import { hubManifestSource } from "./manifest-cache";

const HUB = "https://hub.test";
const A = "https://a.test/";
const B = "https://b.test/";
const REF = "oci://ghcr.io/acme/lib@1.0.0";
const PATH = "oci/ghcr.io/acme/lib/1.0.0/telo.yaml";
const TEXT = "kind: Telo.Library\n";

beforeEach(() => {
  window.localStorage.clear();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  storeAnnouncement(HUB, A, B);
});

const reader = () => hubManifestSource(() => HUB, new HubManifestCaches());
const failureOf = (read: Promise<unknown>) =>
  read.then(
    () => {
      throw new Error("expected a failure");
    },
    (error: Error) => error,
  );
/** What was asked of the caches, leaving out the hub's own re-read. */
const cacheReads = (asked: string[]) => asked.filter((url) => url !== discoveryUrl(HUB));

describe("reading through the announced caches", () => {
  it("asks the hub first, then resolves a ref only a later cache holds", async () => {
    const network = stubNetwork({ [B + PATH]: answering(TEXT) });
    await expect(reader().read(REF)).resolves.toEqual({ text: TEXT, source: REF });
    expect(network.asked()).toEqual([discoveryUrl(HUB), A + PATH, B + PATH]);
  });

  it("names every cache for a ref none holds, without its pin", async () => {
    stubNetwork({ [B + PATH]: answering("", 410) });
    const error = (await failureOf(reader().read(`${REF}#sha256-${"A".repeat(43)}`))) as ManifestNotFoundError;
    expect(error).toBeInstanceOf(ManifestNotFoundError);
    expect(error.message).toBe(
      `${REF} not found in any manifest cache announced by ${HUB}: ${A} (404), ${B} (410)`,
    );
    expect([error.url, error.status]).toEqual([A + PATH, 404]);
    expect(error.attempts).toEqual([
      { url: A + PATH, status: 404 },
      { url: B + PATH, status: 410 },
    ]);
  });

  it.each([
    ["a 503", answering("", 503), "503"],
    ["a transport failure", unreachable, "Failed to fetch"],
    [
      "any other failure",
      answering("<Error><Code>AccessDenied</Code><Message>no</Message></Error>"),
      `The origin returned a non-manifest response for ${REF} (URL: ${A + PATH}): AccessDenied: no`,
    ],
  ])("fails on %s of a cache without asking the next", async (_, route, tail) => {
    const network = stubNetwork({ [A + PATH]: route });
    const error = await failureOf(reader().read(REF));
    expect(error.message).toBe(`${REF} could not be read from ${A}: ${tail}`);
    expect(error.cause).toBeInstanceOf(Error);
    expect(cacheReads(network.asked())).toEqual([A + PATH]);
  });

  it("refuses bytes that do not match the pin with the integrity error", async () => {
    stubNetwork({ [B + PATH]: answering("tampered") });
    const pin = await sha256Base64Url(new TextEncoder().encode(TEXT));
    await expect(reader().read(`${REF}#sha256-${pin}`)).rejects.toBeInstanceOf(IntegrityError);
  });

  it.each(["oci://ghcr.io/acme/lib", "oci://ghcr.io/acme//lib@1.0.0"])(
    "leaves %s, which no cache can address, to the source's own refusal",
    async (ref) => {
      stubNetwork({});
      const error = await failureOf(reader().read(ref));
      expect(error.message.startsWith(`Cannot resolve '${ref}' from the manifest cache`)).toBe(true);
    },
  );

  it("asks a plain-http cache at the address the hub announces", async () => {
    storeAnnouncement(HUB, "http://192.168.1.5:9000/");
    stubNetwork({ [`http://192.168.1.5:9000/${PATH}`]: answering(TEXT) });
    await expect(reader().read(REF)).resolves.toMatchObject({ text: TEXT });
  });

  it("reads an https module's version from its cached copy, going on past a cache without it", async () => {
    const path = "url/mods.test/lib/1.0.0/telo.yaml";
    const network = stubNetwork({ [B + path]: answering(TEXT) });
    await expect(reader().readVersion("https://mods.test/lib/telo.yaml", "1.0.0")).resolves.toBe(TEXT);
    expect(cacheReads(network.asked())).toEqual([A + path, B + path]);
  });
});
