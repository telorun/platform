import { describe, expect, it } from "vitest";

import { CANNOT_SCALE_TO_ZERO, SCALES_EVERY_ENVIRONMENT, scaleFailure, scaleToZeroSwitch } from "../scale-to-zero";

const listed = { scale: true, scaleToZero: true };

describe("the Scale to zero switch", () => {
  it("moves only where the placement leaves the choice and the control plane lists the feature", () => {
    expect(scaleToZeroSwitch({ scaleToZero: true, limits: { scaleToZero: "optional" } }, listed)).toEqual({ checked: true, disabled: false, hint: null });
    expect(scaleToZeroSwitch({ scaleToZero: false, limits: { scaleToZero: "optional" } }, listed)?.checked).toBe(false);
  });

  it("is on and disabled where the placement requires it, even when the control plane does not list the feature", () => {
    const required = { scaleToZero: true, limits: { scaleToZero: "required" } };
    const none = { scale: false, scaleToZero: false };
    expect(scaleToZeroSwitch(required, listed)).toEqual({ checked: true, disabled: true, hint: SCALES_EVERY_ENVIRONMENT });
    expect(scaleToZeroSwitch(required, none)).toEqual({ checked: true, disabled: true, hint: SCALES_EVERY_ENVIRONMENT });
  });

  it("is off and disabled where the placement cannot, or the control plane takes no such request", () => {
    const off = { checked: false, disabled: true, hint: CANNOT_SCALE_TO_ZERO };
    expect(scaleToZeroSwitch({ scaleToZero: false, limits: { scaleToZero: "unavailable" } }, listed)).toEqual(off);
    expect(scaleToZeroSwitch({ scaleToZero: false, limits: { scaleToZero: "optional" } }, { scale: true, scaleToZero: false })).toEqual(off);
  });

  it("is not offered by a control plane that serves none of the members", () => {
    expect(scaleToZeroSwitch({ scaleToZero: undefined as never }, listed)).toBeNull();
  });
});

describe("a failing scale", () => {
  it("is its message and detail while failing, and nothing otherwise", () => {
    expect(scaleFailure({ scaleStatus: "failing", scaleErrorCode: "rollout_failed", scaleErrorMessage: "It keeps exiting.", scaleErrorDetail: "ECONNREFUSED" })).toEqual({
      message: "It keeps exiting.",
      detail: "ECONNREFUSED",
    });
    expect(scaleFailure({ scaleStatus: "applied", scaleErrorMessage: null })).toBeNull();
    expect(scaleFailure({})).toBeNull();
  });
});
