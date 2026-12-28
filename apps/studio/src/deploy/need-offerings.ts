import { parseVersionRange, rangeAccepts } from "@telorun/analyzer";
import type { NeedType, OpenNeedOffering } from "@telorun/deploy-protocol";

/** What a need asks of whatever supplies it. */
export interface NeedRequest {
  type: NeedType;
  /** A range of comparators; null for any version. */
  version: string | null;
  features: readonly string[];
}

/** A need type as a person reads it; types are equal when module and name are, as text. */
export function needTypeWords(type: NeedType): string {
  return `${type.name} of ${type.module}`;
}

/** What an offering is chosen by: its name, its version and the features it carries. */
export function offeringWords(offering: Pick<OpenNeedOffering, "name" | "version" | "features">): string {
  const features = offering.features.length > 0 ? `features ${offering.features.join(", ")}` : "no features";
  return `${offering.name} — version ${offering.version}, ${features}`;
}

/** Whether an offering supplies the need's type and covers its version range and every feature. `byName` compares
 *  only the type's name, for a need type read from a local path. A range that cannot be read is covered by
 *  nothing, as the host judges it. */
export function offeringFits(need: NeedRequest, offering: OpenNeedOffering, byName = false): boolean {
  if (offering.type.name !== need.type.name) return false;
  if (!byName && offering.type.module !== need.type.module) return false;
  if (!need.features.every((feature) => offering.features.includes(feature))) return false;
  if (need.version === null) return true;
  const parsed = parseVersionRange(need.version, "need");
  return parsed.ok && rangeAccepts(parsed.range, offering.version);
}
