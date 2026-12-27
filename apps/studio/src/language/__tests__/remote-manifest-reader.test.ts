import { ManifestNotFoundError, type ManifestSource } from "@telorun/analyzer";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { answering, stubNetwork, storeAnnouncement } from "../../__fixtures__/mock-hub";
import { HubManifestCaches } from "../../hub-discovery";
import { hubManifestSource } from "../../manifest-cache";
import { remoteManifestReader } from "../remote-manifest-reader";

const URI = "oci://ghcr.io/acme/lib@0.2.0";
const HUB = "https://hub.test";

beforeEach(() => {
  window.localStorage.clear();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  storeAnnouncement(HUB, "https://a.test/");
  stubNetwork({});
});

const readerOver = (read: ManifestSource["read"]) =>
  remoteManifestReader(
    () => [source(read)],
    () => HUB,
    new HubManifestCaches(),
  );

function source(read: ManifestSource["read"]): ManifestSource {
  return { supports: () => true, read } as unknown as ManifestSource;
}

describe("remoteManifestReader", () => {
  it("asks once for a manifest the origin does not hold, until the misses are forgotten", async () => {
    const read = vi.fn().mockRejectedValue(new ManifestNotFoundError("gone", "https://x/telo.yaml", 404));
    const reader = readerOver(read);

    await expect(reader(URI)).rejects.toBeInstanceOf(ManifestNotFoundError);
    await expect(reader(URI)).rejects.toBeInstanceOf(ManifestNotFoundError);
    expect(read).toHaveBeenCalledTimes(1);

    reader.forgetMisses();
    await expect(reader(URI)).rejects.toBeInstanceOf(ManifestNotFoundError);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("does not remember a network failure", async () => {
    const read = vi
      .fn()
      .mockRejectedValueOnce(new Error("network down"))
      .mockResolvedValueOnce({ text: "kind: Telo.Library", source: URI });
    const reader = readerOver(read);

    await expect(reader(URI)).rejects.toThrow("network down");
    await expect(reader(URI)).resolves.toEqual({ uri: URI, text: "kind: Telo.Library" });
  });

  it("asks a changed cache list for what the earlier one did not hold", async () => {
    const path = "oci/ghcr.io/acme/lib/0.2.0/telo.yaml";
    const network = stubNetwork({ [`https://b.test/${path}`]: answering("kind: Telo.Library") });
    const announced = new HubManifestCaches();
    const reader = remoteManifestReader(
      () => [hubManifestSource(() => HUB, announced)],
      () => HUB,
      announced,
    );
    await expect(reader(URI)).rejects.toBeInstanceOf(ManifestNotFoundError);

    network.routes[`${HUB}/.well-known/telo-hub`] = () =>
      new Response(JSON.stringify({ manifestCaches: ["https://b.test/"] }));
    announced.refresh(HUB);
    await vi.waitFor(() => expect(reader(URI)).resolves.toMatchObject({ text: "kind: Telo.Library" }));
  });

  it("files a miss under the hub that was asked when the setting changes meanwhile", async () => {
    const path = "oci/ghcr.io/acme/lib/0.2.0/telo.yaml";
    const other = "https://other.test";
    window.localStorage.clear();
    storeAnnouncement(other, "https://b.test/");
    let answer = (_: Response): void => undefined;
    stubNetwork({
      [`${HUB}/.well-known/telo-hub`]: () => new Promise<Response>((resolve) => (answer = resolve)),
      [`https://a.test/${path}`]: answering("kind: Telo.Library"),
    });
    let hub = HUB;
    const announced = new HubManifestCaches();
    const reader = remoteManifestReader(
      () => {
        const configured = hub;
        return [hubManifestSource(() => configured, announced)];
      },
      () => hub,
      announced,
    );

    const first = reader(URI);
    hub = other;
    answer(new Response(JSON.stringify({ manifestCaches: ["https://a.test/"] })));
    await expect(first).resolves.toMatchObject({ text: "kind: Telo.Library" });
    hub = HUB;
    await expect(reader(URI)).resolves.toMatchObject({ text: "kind: Telo.Library" });
  });
});
