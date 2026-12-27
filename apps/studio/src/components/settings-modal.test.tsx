import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import type { AppSettings } from "../model";
import { SettingsModal } from "./SettingsModal";

afterEach(cleanup);

/** Renders the open window and returns every hub address its settings took. */
function renderSettings(): (string | undefined)[] {
  const applied: (string | undefined)[] = [];
  function Host() {
    const [open, setOpen] = useState(true);
    const [settings, setSettings] = useState<AppSettings>({});
    if (applied.at(-1) !== settings.hubUrl) applied.push(settings.hubUrl);
    return <SettingsModal open={open} onOpenChange={setOpen} settings={settings} onChange={setSettings} />;
  }
  render(<Host />);
  return applied;
}

describe("the hub address in Settings", () => {
  it.each([
    ["leaving the field", "{Tab}"],
    ["Enter", "{Enter}"],
    ["closing the window with Escape", "{Escape}"],
  ])("is applied whole on %s, never while it is typed", async (_, key) => {
    const user = userEvent.setup();
    const applied = renderSettings();
    await user.type(screen.getByLabelText("Hub"), "https://hub.test");
    expect(applied).toEqual([]);
    await user.keyboard(key);
    expect(applied).toEqual(["https://hub.test"]);
  });
});
