import type { DeploymentError } from "@telorun/deploy-protocol";

/** What failed in its own words: for an app that exits, the last lines it wrote, which went with its instance. Nothing
 *  beside diagnostics, whose first it repeats. */
export function ErrorDetail({ error }: { error: DeploymentError }) {
  if (!error.detail || (error.diagnostics?.length ?? 0) > 0) return null;
  return (
    <pre className="max-h-48 w-full overflow-auto whitespace-pre-wrap rounded bg-muted p-2 text-xs" aria-label="Failure detail">
      {error.detail}
    </pre>
  );
}
