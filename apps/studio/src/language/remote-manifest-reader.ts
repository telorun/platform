import { HttpSource, ManifestNotFoundError, isOciRef, type ManifestSource } from "@telorun/analyzer";
import type { RemoteReader } from "@telorun/language-host";
import { hubManifestCaches, type HubManifestCaches } from "../hub-discovery";

/** A remote reader that remembers what the origin definitively does not hold. */
export interface RemoteManifestReader extends RemoteReader {
  /** Forgets every remembered miss, so the next read asks the origin again. */
  forgetMisses(): void;
}

/**
 * Every non-`file:` read the engine asks for, through the transports studio's
 * own loader uses: `oci://` against the manifest caches the hub announces (a
 * browser cannot speak OCI; a pinned ref is verified against the fetched
 * bytes), `https://` directly. `settingsSources` is read per request, so a
 * changed hub setting applies to the next read.
 *
 * A 404 / 410 is remembered for the reader's life — a session's — and
 * re-raised as it was, so the module stays unresolved without being asked for
 * again after every edit. An `oci://` miss is one of the announced caches, so a
 * changed list asks again. A transport failure is never remembered.
 */
export function remoteManifestReader(
  settingsSources: () => ManifestSource[],
  hub: () => string,
  announced: HubManifestCaches = hubManifestCaches,
): RemoteManifestReader {
  const https = new HttpSource();
  const misses = new Map<string, ManifestNotFoundError>();
  const read: RemoteReader = async (uri) => {
    // Read with the hub, before waiting: a miss is filed under the hub that was asked.
    const sources = [...settingsSources(), https];
    const key = isOciRef(uri) ? [uri, hub(), ...(await announced.of(hub()))].join("\n") : uri;
    const known = misses.get(key);
    if (known) throw known;
    const source = sources.find((s) => s.supports(uri));
    if (!source) throw new Error(`studio has no transport for '${uri}'.`);
    try {
      const { text, source: resolved } = await source.read(uri);
      return { uri: resolved, text };
    } catch (error) {
      if (error instanceof ManifestNotFoundError) misses.set(key, error);
      throw error;
    }
  };
  return Object.assign(read, { forgetMisses: () => misses.clear() });
}
