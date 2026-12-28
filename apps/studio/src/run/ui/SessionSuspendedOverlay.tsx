import { Moon, Play } from "lucide-react";
import { useState } from "react";

import { Button } from "../../components/ui/button";
import { endedBySuspension, useRun, type RunRecord } from "../context";

interface Props {
  run: Pick<RunRecord, "app" | "appPath" | "status">;
  /** Start the application, which resumes the session. */
  onRun: () => void;
}

/** Over the output of a run its session's suspension ended: the output reads as if the application still ran. */
export function SessionSuspendedOverlay({ run, onRun }: Props) {
  const [hidden, setHidden] = useState(false);
  const { session, isStartingApp, runWaitFor } = useRun();
  if (hidden || session?.status?.kind !== "suspended" || !endedBySuspension(run.status)) return null;
  const starting = isStartingApp(run.appPath) || runWaitFor(run.appPath) !== null;
  return (
    <div className="absolute inset-0 z-10 flex items-center justify-center bg-white/70 p-4 dark:bg-zinc-950/70">
      <div
        role="status"
        className="flex max-w-sm flex-col items-center gap-2 rounded-lg border border-zinc-200 bg-white p-4 text-center shadow-lg dark:border-zinc-800 dark:bg-zinc-900"
      >
        <Moon className="size-5 text-zinc-500 dark:text-zinc-400" aria-hidden />
        <p className="text-sm font-medium text-zinc-900 dark:text-zinc-100">Session suspended</p>
        <p className="text-xs text-zinc-600 dark:text-zinc-400">
          {run.app} stopped running with it. Run it again to resume the session.
        </p>
        <div className="mt-1 flex gap-2">
          <Button size="xs" onClick={onRun} disabled={starting}>
            <Play className="size-2.5 fill-current" aria-hidden />
            Run again
          </Button>
          <Button size="xs" variant="outline" onClick={() => setHidden(true)}>
            Show output
          </Button>
        </div>
      </div>
    </div>
  );
}
