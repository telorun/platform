import { Loader2 } from "lucide-react";
import { useId, useState } from "react";

import { deployRefusalWords } from "../../deploy/deploy-refusals";
import { scaleFailure, scaleToZeroSwitch } from "../../deploy/scale-to-zero";
import type { EnvironmentView } from "../../deploy/use-deployments";
import { Switch } from "../ui/switch";

/**
 * The environment's Scale to zero switch, sent through `scale` as `scaleToZero` alone, with the hint that
 * says why it cannot be moved and the refusal of the last move; and the failure of a scale or of a start
 * on a connection, its detail beneath.
 */
export function ScaleToZeroControl({ view, onChanged }: { view: EnvironmentView; onChanged: () => void }) {
  const { client } = view.controlPlane;
  const { environment } = view;
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const state = scaleToZeroSwitch(environment, { scale: client.supports("scale"), scaleToZero: client.supports("scale.toZero") });
  const failure = scaleFailure(environment);
  if (state === null && failure === null) return null;

  const move = async (scaleToZero: boolean) => {
    setBusy(true);
    setRefusal(null);
    try {
      await client.call("scale", { path: { environment: environment.id }, body: { scaleToZero } });
      onChanged();
    } catch (error) {
      setRefusal(deployRefusalWords(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mt-2 space-y-1 text-xs">
      {state && (
        <div className="flex items-center gap-2">
          <Switch
            id={id}
            checked={state.checked}
            disabled={state.disabled || busy}
            aria-describedby={`${id}-note`}
            onCheckedChange={(next) => void move(next)}
          />
          <label htmlFor={id}>Scale to zero</label>
          {busy && <Loader2 className="size-3 animate-spin" />}
        </div>
      )}
      <div id={`${id}-note`} className="space-y-1">
        {state?.hint && <p className="text-muted-foreground">{state.hint}</p>}
        {refusal && <p role="alert" className="whitespace-pre-wrap text-destructive">{refusal}</p>}
      </div>
      {failure && (
        <div role="status" className="space-y-0.5 text-destructive">
          <p className="whitespace-pre-wrap">{failure.message}</p>
          {failure.detail && <p className="whitespace-pre-wrap font-mono text-muted-foreground">{failure.detail}</p>}
        </div>
      )}
    </div>
  );
}
