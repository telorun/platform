import { Bot, CheckCircle2, XCircle } from "lucide-react";
import { useEffect, useState } from "react";
import type { ToolCallView } from "@/agent";
import { Loader } from "@/components/ai-elements/loader";
import { MessageResponse } from "@/components/ai-elements/message";

/** The `ai` module's tool that starts a specialist. */
export const SPECIALIST_TOOL = "run_subagent";

const SPECIALISTS: Readonly<Record<string, string>> = {
  architect: "Architect",
  kind_builder: "Kind builder",
  backend_builder: "Backend builder",
  frontend_builder: "Frontend builder",
  reviewer: "Reviewer",
};

/** A call that names no type is a general helper. */
function specialistName(type: unknown): string {
  if (typeof type !== "string" || type === "") return "General helper";
  if (SPECIALISTS[type]) return SPECIALISTS[type];
  const words = type.replace(/_/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Who a `run_subagent` call starts, and on what. */
export function specialistCall(args: unknown): { name: string; task: string } {
  const { subagent_type, description } = (args ?? {}) as { subagent_type?: unknown; description?: unknown };
  return { name: specialistName(subagent_type), task: typeof description === "string" ? description : "" };
}

export function durationLabel(milliseconds: number): string {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  return seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** How long since `startedAt`, while it goes on. */
function Elapsed({ startedAt }: { startedAt: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return <> for {durationLabel(now - startedAt)}</>;
}

/** One specialist's work: who, on what, for how long, and what it answered. Its
 *  own steps are not in the turn's stream. */
export function SpecialistCard({ tool, turnRunning }: { tool: ToolCallView; turnRunning: boolean }) {
  const { name, task } = specialistCall(tool.args);
  const working = tool.state === "running" && turnRunning;
  const answer = typeof tool.output === "string" ? tool.output : tool.output == null ? "" : JSON.stringify(tool.output);

  return (
    <div role="group" aria-label={name} className="mb-1.5 w-full rounded-md border text-xs">
      <div className="flex flex-wrap items-center gap-2 px-2.5 py-1.5">
        <Bot className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
        <span className="font-medium">{name}</span>
        <span className="min-w-0 flex-1 break-words text-muted-foreground">{task}</span>
        {working ? (
          <span className="flex items-center gap-1 text-muted-foreground">
            <Loader size={12} />
            <span>
              Working
              {tool.startedAt !== undefined && <Elapsed startedAt={tool.startedAt} />}
            </span>
          </span>
        ) : tool.state === "running" ? (
          <span className="text-muted-foreground">Stopped before it answered</span>
        ) : tool.state === "error" ? (
          <XCircle className="size-3.5 shrink-0 text-red-600" aria-label="Failed" />
        ) : (
          <CheckCircle2 className="size-3.5 shrink-0 text-green-600" aria-label="Answered" />
        )}
      </div>
      {answer && (
        <div
          className={
            tool.state === "error"
              ? "max-h-64 overflow-y-auto border-t px-2.5 py-1.5 whitespace-pre-wrap text-destructive"
              : "max-h-64 overflow-y-auto border-t px-2.5 py-1.5"
          }
        >
          {tool.state === "error" ? answer : <MessageResponse>{answer}</MessageResponse>}
        </div>
      )}
    </div>
  );
}
