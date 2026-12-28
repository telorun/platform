import type { NeedClaim, NeedValues, OpenNeedOffering } from "@telorun/deploy-protocol";

import { offeringFits, type NeedRequest } from "./need-offerings";

/** The need types a host supplies itself, which `telo deploy` asks nobody for. */
const HOST_SUPPLIED = new Set([
  "Telo.PublicUrl",
  "Telo.PublicHostPattern",
  "Telo.DurableDirectory",
  "Telo.GeneratedSecretKey",
  "Telo.GeneratedPassword",
  "Telo.DesktopHost",
]);

export interface NeedField {
  name: string;
  required: boolean;
  sensitive: boolean;
}

/** A need a version declares, as its `telo needs report` says it. */
export interface DeclaredNeed extends NeedRequest {
  path: string;
  optional: boolean;
  /** Some configuration requires it. */
  required: boolean;
  /** Only some configurations do. */
  conditional: boolean;
  fields: NeedField[];
}

interface ReportEntry {
  path: string;
  type: { module: string; name: string };
  version: string | null;
  features: string[];
  optional: boolean;
  required: boolean;
  requiredWhen?: unknown[];
  fields: Record<string, { required: boolean; sensitive: boolean }>;
}

/** The needs of a report a person may supply, in the report's order. */
export function declaredNeeds(report: Readonly<Record<string, unknown>>): DeclaredNeed[] {
  const { needs } = report as { needs: ReportEntry[] };
  return needs
    .filter((need) => !HOST_SUPPLIED.has(`${need.type.module}.${need.type.name}`))
    .map((need) => ({
      path: need.path,
      type: need.type,
      version: need.version,
      features: need.features,
      optional: need.optional,
      required: need.required,
      conditional: need.requiredWhen !== undefined,
      fields: Object.entries(need.fields).map(([name, field]) => ({ name, required: field.required, sensitive: field.sensitive })),
    }));
}

/** One need of an environment: what the version declares of it, what is saved, and what claims hold for it. */
export interface NeedRow {
  path: string;
  /** Null for a need that is saved or claimed and not declared by the report read. */
  declared: DeclaredNeed | null;
  saved: NeedValues | null;
  /** The claim attached to it. */
  attached: NeedClaim | null;
  /** A claim detached from it, which a deployment declaring it takes back. */
  detached: NeedClaim | null;
}

/** The declared needs first, then those only saved or claimed, by path. */
export function needRows(declared: readonly DeclaredNeed[], saved: readonly NeedValues[], claims: readonly NeedClaim[]): NeedRow[] {
  const known = new Set(declared.map((need) => need.path));
  const extra = [...saved.map((one) => one.need), ...claims.flatMap((claim) => (claim.need === null ? [] : [claim.need]))];
  const paths = [...known, ...[...new Set(extra.filter((path) => !known.has(path)))].sort()];
  return paths.map((path) => ({
    path,
    declared: declared.find((need) => need.path === path) ?? null,
    saved: saved.find((one) => one.need === path) ?? null,
    attached: claims.find((claim) => claim.need === path) ?? null,
    detached: claims.find((claim) => claim.need === null && claim.detachedFrom === path && claim.state !== "deleting") ?? null,
  }));
}

/**
 * What supplies a need, or why it has nothing, in words; `missing` is what a deployment would refuse.
 * `runningValues`: where the declaring report is the running deployment's, the needs it recorded values for.
 * A required need it runs with none for, and no claim, is one the host supplies.
 */
export function needStanding(
  row: NeedRow,
  offerings: readonly OpenNeedOffering[],
  runningValues: ReadonlySet<string> | null = null,
): { words: string; missing: boolean } {
  const { saved, attached, detached, declared } = row;
  const supplied = (words: string) => ({ words, missing: false });
  if (saved?.offering) return supplied(`Offering ${saved.offering}`);
  if (saved) return supplied(`Values set: ${saved.fields.join(", ")}`);
  if (attached) return supplied(`Supplied by offering ${attached.offering}`);
  if (!declared) return supplied("Not declared by the deployed version");
  if (detached) return supplied(`The next deployment takes back what offering ${detached.offering} made for it`);
  const needed = declared.required && !declared.optional;
  if (!needed) return supplied("Optional, not set");
  if (declared.conditional) return supplied("Required in some configurations, not set");
  // A host takes an offering by itself only for a type with a published identity.
  const fitting = declared.type.module.startsWith("./") ? [] : offerings.filter((offering) => offeringFits(declared, offering, false));
  if (fitting.length === 0) {
    const hostSupplies = runningValues !== null && !runningValues.has(row.path);
    return hostSupplies ? supplied("Supplied by the host") : { words: "Required, not set", missing: true };
  }
  const by = fitting.length === 1 ? `offering ${fitting[0]!.name}` : "an offering";
  return supplied(`The next deployment supplies it from ${by}`);
}
