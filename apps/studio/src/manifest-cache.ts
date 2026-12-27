/** Studio's one reader of manifest caches. A browser cannot speak the OCI
 *  protocol, so `oci://` manifests are read from the static caches the hub
 *  announces, and no other code builds a manifest-cache source. */

import {
  IntegrityError,
  ManifestCacheSource,
  ManifestNotFoundError,
  isOciRef,
  manifestCacheUrl,
  ociManifestCacheCoords,
  splitIntegrity,
  verifiedFetch,
  type ManifestSource,
} from "@telorun/analyzer";
import { moduleManifestCacheUrl } from "@telorun/ide-support";
import { hubManifestCaches, type HubManifestCaches } from "./hub-discovery";

export interface HubManifestSource extends ManifestSource {
  /** The `telo.yaml` of one version of a module, `null` for a ref no cache can
   *  address. An `https://` module is read from its cached copy. */
  readVersion(baseRef: string, version: string): Promise<string | null>;
}

/** Joining a relative import onto an `oci://` ref reads no cache, so this source
 *  has no base and is never read. */
const ociRefs = new ManifestCacheSource([""]);

/** `hub` is read per request, so a changed setting applies to the next one. */
export function hubManifestSource(
  hub: () => string,
  announced: HubManifestCaches = hubManifestCaches,
): HubManifestSource {
  /** Asks the announced caches in order, going on only where one does not hold
   *  `ref`; `ask` requests it from one of them. */
  async function fromAnnounced<T>(ref: string, ask: (cache: string) => Promise<T>): Promise<T> {
    const address = hub();
    const caches = await announced.of(address);
    const missed: { cache: string; error: ManifestNotFoundError }[] = [];
    for (const cache of caches) {
      try {
        return await ask(cache);
      } catch (error) {
        if (error instanceof ManifestNotFoundError) missed.push({ cache, error });
        else if (error instanceof IntegrityError) throw error;
        else if (isOciRef(ref) && !addressable(ref, cache)) throw error;
        else throw readFailure(ref, cache, error);
      }
    }
    const answers = missed.map(({ cache, error }) => `${cache} (${error.status})`).join(", ");
    const [first] = missed;
    throw new ManifestNotFoundError(
      `${splitIntegrity(ref).base} not found in any manifest cache announced by ${address}: ${answers}`,
      first.error.url,
      first.error.status,
      missed.flatMap(({ error }) => error.attempts),
    );
  }

  return {
    supports: (url) => isOciRef(url),
    read: (ref) => fromAnnounced(ref, (cache) => new ManifestCacheSource([cache]).read(ref)),
    resolveRelative: (base, relative) => ociRefs.resolveRelative(base, relative),
    async readVersion(baseRef, version) {
      const ref = `${baseRef}@${version}`;
      return fromAnnounced(ref, async (cache) => {
        const url = moduleManifestCacheUrl(baseRef, version, cache);
        return url ? (await verifiedFetch(url, undefined, ref)).text : null;
      });
    },
  };
}

function addressable(ref: string, cache: string): boolean {
  const coords = ociManifestCacheCoords(ref);
  return !!coords && !!manifestCacheUrl(coords, cache);
}

/** A cache's failure other than not-found, naming the cache. The status is taken
 *  from the analyzer's fetch failure message where it opens with one. */
function readFailure(ref: string, cache: string, cause: unknown): Error {
  const message = cause instanceof Error ? cause.message : String(cause);
  const opening = `Failed to fetch manifest ${ref}: `;
  const status = message.startsWith(opening)
    ? /^\d{3}(?!\d)/.exec(message.slice(opening.length))?.[0]
    : undefined;
  return new Error(`${splitIntegrity(ref).base} could not be read from ${cache}: ${status ?? message}`, {
    cause,
  });
}
