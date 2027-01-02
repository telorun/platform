import { encodeEvent } from "@telorun/deploy-protocol";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import { deployHost } from "./__fixtures__/deploy-host";
import { EnvironmentPanel } from "./EnvironmentPanel";

afterEach(() => cleanup());

it("shows logs as they arrive", async () => {
  let log!: ReadableStreamDefaultController<Uint8Array>;
  const { controlPlane, project, stage, app } = deployHost({
    features: ["logs"],
    handlers: () => ({
      streamLogs: () => ({
        status: 200,
        raw: new ReadableStream<Uint8Array>({ start: (controller) => void (log = controller) }),
        headers: { "content-type": "text/event-stream" },
      }),
    }),
  });
  const { app: made, environment } = app("shop");
  const write = (text: string) =>
    log.enqueue(
      new TextEncoder().encode(
        encodeEvent({ data: { type: "line", time: new Date(0).toISOString(), instance: "a", deploymentId: null, run: 0, stream: "stdout", truncated: false, kind: "text", text } }),
      ),
    );
  render(<EnvironmentPanel view={{ key: environment.id, controlPlane, project, stage, app: made, environment }} onChanged={() => undefined} />);
  fireEvent.click(screen.getByRole("button", { name: "Logs" }));
  await waitFor(() => expect(log).toBeDefined());

  await act(async () => write("listening on 8080"));
  await act(async () => write("GET / 200"));
  await waitFor(() => expect(screen.getByLabelText("Logs").textContent).toBe("a  listening on 8080\na  GET / 200"));
});
