import type { ManifestSource } from "@telorun/analyzer";
import { resolveHubUrl } from "../hub-search";
import { hubManifestSource } from "../manifest-cache";
import type { AppSettings } from "../model";
import { CheckoutSource, checkoutFiles } from "./checkout-files";

/** The manifest sources the editor's loader puts ahead of its own.
 *
 *  `oci://` imports resolve against the manifest caches the configured hub
 *  announces. A development build adds the checkout it is served from, ahead of
 *  the workspace's own adapter, which would otherwise claim its paths. */
export function createManifestSources(settings: AppSettings): ManifestSource[] {
  const checkout = checkoutFiles();
  return [
    hubManifestSource(() => resolveHubUrl(settings.hubUrl)),
    ...(checkout ? [new CheckoutSource(checkout)] : []),
  ];
}
