import { createVersionCompatibility, type VersionCompatibilityCheck } from "@telorun/ide-support";
import { useMemo } from "react";
import { resolveHubUrl } from "../../hub-search";
import { hubManifestSource } from "../../manifest-cache";

/** One compatibility check, memoized per module and version, shared by every
 *  affordance in the Imports view.
 *
 *  Shared on purpose: the badge asks about the newest version, and opening the
 *  picker asks about the same one again. A published version's declared
 *  requirement is immutable, so a second read could only ever return the same
 *  answer — and this view re-renders on every analysis pass. */
export function useVersionCompatibility(hubUrl: string | undefined): VersionCompatibilityCheck {
  return useMemo(() => {
    const caches = hubManifestSource(() => resolveHubUrl(hubUrl));
    return createVersionCompatibility((baseRef, version) => caches.readVersion(baseRef, version));
  }, [hubUrl]);
}
