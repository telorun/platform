import type { Environment } from "@telorun/deploy-protocol";

export const SCALES_EVERY_ENVIRONMENT = "This placement scales every environment to zero";
export const CANNOT_SCALE_TO_ZERO = "This placement cannot scale an environment to zero";

/** What the control plane lists of scale to zero: `scale` itself and the member `scaleToZero` of its request. */
export interface ScaleToZeroFeatures {
  scale: boolean;
  scaleToZero: boolean;
}

export interface ScaleToZeroSwitch {
  checked: boolean;
  disabled: boolean;
  /** Why the switch cannot be moved; null while it can. */
  hint: string | null;
}

/**
 * The environment's Scale to zero switch, or null where the control plane serves nothing of it (one older
 * than the setting). Where the placement requires it, it is on whatever the control plane lists, since a
 * host may require it without listing the feature; it moves only where the placement leaves the choice
 * and the control plane takes the member.
 */
export function scaleToZeroSwitch(
  environment: Pick<Environment, "scaleToZero"> & { limits?: { scaleToZero?: string } },
  features: ScaleToZeroFeatures,
): ScaleToZeroSwitch | null {
  const limit = environment.limits?.scaleToZero;
  if (limit === undefined) return null;
  if (limit === "required") return { checked: true, disabled: true, hint: SCALES_EVERY_ENVIRONMENT };
  const choosable = limit === "optional" && features.scale && features.scaleToZero;
  if (choosable) return { checked: environment.scaleToZero === true, disabled: false, hint: null };
  return { checked: limit !== "unavailable" && environment.scaleToZero === true, disabled: true, hint: CANNOT_SCALE_TO_ZERO };
}

/** The failure of a scale or of a start on a connection, as the control plane words it; null while none stands. */
export function scaleFailure(
  environment: Partial<Pick<Environment, "scaleStatus" | "scaleErrorCode" | "scaleErrorMessage" | "scaleErrorDetail">>,
): { message: string; detail: string | null } | null {
  if (environment.scaleStatus !== "failing") return null;
  return {
    message: environment.scaleErrorMessage ?? environment.scaleErrorCode ?? "Scaling failed.",
    detail: environment.scaleErrorDetail ?? null,
  };
}
