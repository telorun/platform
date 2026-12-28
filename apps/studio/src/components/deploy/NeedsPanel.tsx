import type { NeedValues, NeedClaim, OpenNeedOffering } from "@telorun/deploy-protocol";
import { Loader2 } from "lucide-react";
import { useEffect, useId, useState } from "react";

import { pages } from "../../deploy/deploy-flow";
import { deployRefusalWords } from "../../deploy/deploy-refusals";
import { declaredNeeds, needRows, needStanding, type DeclaredNeed, type NeedRow } from "../../deploy/environment-needs";
import { needTypeWords, offeringFits, offeringWords } from "../../deploy/need-offerings";
import type { EnvironmentView } from "../../deploy/use-deployments";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { RadioGroup, RadioGroupItem } from "../ui/radio-group";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "../ui/select";

interface Read {
  /** Null where no deployment read says what the version declares. */
  declared: DeclaredNeed[] | null;
  /** The needs the running deployment recorded values for; null where the report read is not its. */
  runningValues: ReadonlySet<string> | null;
  saved: NeedValues[];
  claims: NeedClaim[];
}

/**
 * What the latest deployment says the version declares; a latest one that says nothing yet, the current one.
 * Where the report read is the running deployment's, also which needs it recorded values for.
 */
async function readDeclared(
  { controlPlane, environment }: EnvironmentView,
  signal: AbortSignal,
): Promise<Pick<Read, "declared" | "runningValues"> | null> {
  const ids = [environment.latestDeploymentId, environment.currentDeploymentId];
  for (const id of new Set(ids)) {
    if (id === null) continue;
    const { body } = await controlPlane.client.call("getDeployment", { path: { deployment: id }, signal });
    const report = body.spec?.needsReport;
    if (!report) continue;
    const running = id === environment.currentDeploymentId;
    return { declared: declaredNeeds(report), runningValues: running ? new Set(body.spec!.needs.map((one) => one.need)) : null };
  }
  return null;
}

/**
 * The needs of an environment and what supplies each: values, which are written and never shown, or an
 * offering. Saving either deploys nothing.
 */
export function NeedsPanel({ view, onChanged }: { view: EnvironmentView; onChanged: () => void }) {
  const { client } = view.controlPlane;
  const { environment } = view;
  const [read, setRead] = useState<Read | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [writes, setWrites] = useState(0);

  useEffect(() => {
    const control = new AbortController();
    const { signal } = control;
    const path = { environment: environment.id };
    Promise.all([
      readDeclared(view, signal),
      pages(async (cursor) => (await client.call("listNeeds", { path, query: { limit: 100, cursor }, signal })).body),
      client.supports("needClaims")
        ? pages(async (cursor) => (await client.call("listNeedClaims", { path, query: { limit: 100, cursor }, signal })).body)
        : Promise.resolve([]),
    ]).then(
      ([found, saved, claims]) => {
        setRead({ declared: found?.declared ?? null, runningValues: found?.runningValues ?? null, saved, claims });
        setError(null);
      },
      (cause: unknown) => {
        if (!signal.aborted) setError(deployRefusalWords(cause));
      },
    );
    return () => control.abort();
    // The environment is a new object at every refresh of the view, which reads again.
  }, [client, environment, writes]);

  const failure = error && <p role="alert" className="whitespace-pre-wrap text-xs text-destructive">{error}</p>;
  if (!read) return failure ? <div className="mt-2">{failure}</div> : <p className="mt-2 text-xs text-muted-foreground">Reading needs…</p>;
  const rows = needRows(read.declared ?? [], read.saved, read.claims);
  const written = () => {
    setWrites((n) => n + 1);
    onChanged();
  };
  return (
    <div className="mt-2 space-y-2 text-xs">
      {failure}
      {read.declared === null && (
        <p className="text-muted-foreground">
          {environment.latestDeploymentId === null
            ? "Needs are listed after the first deployment."
            : "No deployment here has said yet what the app declares."}
        </p>
      )}
      {read.declared !== null && rows.length === 0 && <p className="text-muted-foreground">The app declares no need for you to supply.</p>}
      {rows.length > 0 && (
        <ul className="space-y-2" aria-label="Needs">
          {rows.map((row) => (
            <Need key={row.path} view={view} row={row} runningValues={read.runningValues} onWritten={written} />
          ))}
        </ul>
      )}
    </div>
  );
}

type Source = "values" | "offering";

function Need({
  view,
  row,
  runningValues,
  onWritten,
}: {
  view: EnvironmentView;
  row: NeedRow;
  runningValues: ReadonlySet<string> | null;
  onWritten: () => void;
}) {
  const { client } = view.controlPlane;
  const { environment } = view;
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const standing = needStanding(row, environment.needOfferings, runningValues);
  const claim = row.attached;

  const write = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
      setOpen(false);
      onWritten();
    } catch (cause) {
      setError(deployRefusalWords(cause));
    } finally {
      setBusy(false);
    }
  };
  const path = { environment: environment.id, need: row.path };
  const set = (body: { values: Record<string, string> } | { offering: string }) =>
    write(() => client.call("setNeed", { path, body }));

  return (
    <li className="space-y-1 rounded border border-zinc-200 p-2 dark:border-zinc-800" aria-label={`Need ${row.path}`}>
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-mono">{row.path}</span>
        {row.declared && <span className="break-all text-muted-foreground">{needTypeWords(row.declared.type)}</span>}
        <span className="flex-1" />
        {row.declared && (
          <Button size="xs" variant="outline" aria-expanded={open} aria-label={`${open ? "Close" : "Supply"} ${row.path}`} onClick={() => setOpen(!open)}>
            {open ? "Close" : "Supply"}
          </Button>
        )}
        {row.saved && (
          <Button size="xs" variant="ghost" disabled={busy} aria-label={`Unset ${row.path}`} onClick={() => void write(() => client.call("unsetNeed", { path }))}>
            Unset
          </Button>
        )}
      </div>
      <p className={standing.missing ? "text-amber-700 dark:text-amber-300" : "text-muted-foreground"}>{standing.words}</p>
      {claim && (
        <p className={claim.state === "failing" ? "text-destructive" : "text-muted-foreground"}>
          Claim from {claim.offering}: {claim.state}
          {claim.message ? ` — ${claim.message}` : ""}
        </p>
      )}
      {error && <p role="alert" className="whitespace-pre-wrap text-destructive">{error}</p>}
      {open && row.declared && (
        <Supply row={row} declared={row.declared} offerings={environment.needOfferings} busy={busy} onSet={set} />
      )}
    </li>
  );
}

function Supply({
  row,
  declared,
  offerings,
  busy,
  onSet,
}: {
  row: NeedRow;
  declared: DeclaredNeed;
  offerings: readonly OpenNeedOffering[];
  busy: boolean;
  onSet: (body: { values: Record<string, string> } | { offering: string }) => Promise<void>;
}) {
  const id = useId();
  const [source, setSource] = useState<Source>(row.saved?.offering || (!row.saved && row.attached) ? "offering" : "values");
  const [values, setValues] = useState<Record<string, string>>({});
  const fitting = offerings.filter((offering) => offeringFits(declared, offering, true));
  const [chosen, setChosen] = useState(row.saved?.offering ?? row.attached?.offering ?? "");
  const offering = fitting.find((candidate) => candidate.name === chosen);
  const claim = row.attached;
  const given = Object.fromEntries(Object.entries(values).filter(([, value]) => value !== ""));
  const complete = Object.keys(given).length > 0 && declared.fields.every((field) => !field.required || field.name in given);

  return (
    <div className="space-y-2 pt-1">
      <RadioGroup value={source} onValueChange={(next) => setSource(next as Source)} aria-label={`${row.path} is supplied by`}>
        {(["values", "offering"] as const).map((one) => (
          <div key={one} className="flex items-center gap-1">
            <RadioGroupItem id={`${id}-${one}`} value={one} />
            <label htmlFor={`${id}-${one}`}>{one === "values" ? "Values" : "Offering"}</label>
          </div>
        ))}
      </RadioGroup>
      {source === "values" ? (
        <form
          className="space-y-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (complete) void onSet({ values: given });
          }}
        >
          {claim && (
            <p className="text-amber-700 dark:text-amber-300">
              Offering {claim.offering} supplies this need. Values saved here replace it: once a deployment with them is healthy, the
              claim is detached, and its data is deleted 30 days later.
            </p>
          )}
          <div className="flex flex-wrap items-end gap-2">
            {declared.fields.map((field) => (
              <label key={field.name} className="flex flex-col gap-0.5">
                <span className="font-mono">
                  {field.name}
                  {field.required ? "" : " (optional)"}
                </span>
                <Input
                  className="h-7 w-64"
                  type={field.sensitive ? "password" : "text"}
                  autoComplete="off"
                  required={field.required}
                  value={values[field.name] ?? ""}
                  onChange={(event) => setValues({ ...values, [field.name]: event.target.value })}
                />
              </label>
            ))}
            <Button size="xs" type="submit" disabled={busy || !complete}>
              {busy && <Loader2 className="animate-spin" />}
              Save values
            </Button>
          </div>
          <p className="text-muted-foreground">Values are never shown. Saving replaces every field and takes effect at the next deployment.</p>
        </form>
      ) : fitting.length === 0 ? (
        <p className="text-muted-foreground">No offering open to this environment fits this need.</p>
      ) : (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <Select value={offering ? chosen : ""} onValueChange={setChosen} disabled={busy}>
              <SelectTrigger size="sm" className="min-w-64" aria-label={`Offering for ${row.path}`}>
                <SelectValue placeholder="Choose an offering" />
              </SelectTrigger>
              <SelectContent>
                {fitting.map((candidate) => (
                  <SelectItem key={candidate.name} value={candidate.name}>
                    {offeringWords(candidate)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button size="xs" disabled={busy || !offering || row.saved?.offering === chosen} onClick={() => void onSet({ offering: chosen })}>
              {busy && <Loader2 className="animate-spin" />}
              Use offering
            </Button>
          </div>
          {claim && offering && claim.offering !== chosen && (
            <p className="text-amber-700 dark:text-amber-300">
              This need holds data from offering {claim.offering}. With {chosen} it starts empty; once a deployment is healthy, what{" "}
              {claim.offering} holds is detached and deleted 30 days later.
            </p>
          )}
          <p className="text-muted-foreground">Takes effect at the next deployment.</p>
        </div>
      )}
    </div>
  );
}
