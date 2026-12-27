import { useEffect } from "react";
import { hubManifestCaches } from "../hub-discovery";
import { resolveHubUrl } from "../hub-search";

/** Re-reads what the configured hub announces on every page load and whenever
 *  the setting changes. Call it before anything that loads manifests, so the
 *  request is issued first. */
export function useHubDiscovery(hubUrl: string | undefined): void {
  const hub = resolveHubUrl(hubUrl);
  useEffect(() => hubManifestCaches.refresh(hub), [hub]);
}
