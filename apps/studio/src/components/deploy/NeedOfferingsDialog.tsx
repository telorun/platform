import type { Environment, NeedOffering, Project } from "@telorun/deploy-protocol";
import { Loader2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { DeployRefusal } from "../../deploy/deploy-client";
import type { DeployControlPlane } from "../../deploy/control-planes";
import { listApps, listProjects, listStages } from "../../deploy/deploy-flow";
import { deployRefusalWords } from "../../deploy/deploy-refusals";
import { needTypeWords } from "../../deploy/need-offerings";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "../ui/alert-dialog";
import { Button } from "../ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "../ui/dialog";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "../ui/select";
import { ProjectAccessForm, RegisterOfferingForm, accessWords } from "./NeedOfferingForms";

const DOCS = "https://github.com/telorun/platform/blob/main/docs/need-offerings.md";
const PAGE = 50;

/** The button a host's admin opens the need offerings with, and its dialog. */
export function NeedOfferings({ controlPlanes, onChanged }: { controlPlanes: readonly DeployControlPlane[]; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [address, setAddress] = useState<string | null>(null);
  const chosen = controlPlanes.find((entry) => entry.address === address) ?? controlPlanes[0]!;
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        // What the environments may pick is read again.
        if (!next) onChanged();
      }}
    >
      <DialogTrigger asChild>
        <Button size="xs" variant="outline">
          Need offerings
        </Button>
      </DialogTrigger>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>Need offerings</DialogTitle>
          <DialogDescription>The provisioners {chosen.name} offers to apps that need something made for them.</DialogDescription>
        </DialogHeader>
        {controlPlanes.length > 1 && (
          <div className="flex items-center gap-2 text-xs">
            <span>Server</span>
            <Select value={chosen.address} onValueChange={setAddress}>
              <SelectTrigger size="sm" aria-label="Server">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {controlPlanes.map((entry) => (
                  <SelectItem key={entry.address} value={entry.address}>
                    {entry.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}
        <Offerings key={chosen.address} controlPlane={chosen} />
      </DialogContent>
    </Dialog>
  );
}

/** Where an offering's environment is: by name, or by id where the environment is gone. */
interface Where {
  environment: string;
  target: string;
}

interface Read {
  items: NeedOffering[];
  where: ReadonlyMap<string, Where>;
  projects: Project[];
  nextCursor: string | null;
}

/** The first `pages` pages of the host's offerings, with what names each one's environment and projects. */
async function readOfferings({ client }: DeployControlPlane, pages: number, signal: AbortSignal): Promise<Read> {
  const items: NeedOffering[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < pages; page++) {
    const { body } = await client.call("listNeedOfferings", { query: { limit: PAGE, cursor }, signal });
    items.push(...body.items);
    cursor = body.nextCursor ?? undefined;
    if (cursor === undefined) break;
  }
  const projects = await listProjects(client, signal);
  const found = await Promise.all(
    items.map(async (item) => {
      try {
        return (await client.call("getEnvironment", { path: { environment: item.environmentId }, signal })).body;
      } catch (cause) {
        // The offering outlives an environment that is deleted, and is still managed here.
        if (cause instanceof DeployRefusal && cause.code === "not_found") return null;
        throw cause;
      }
    }),
  );
  const environments: Environment[] = found.filter((environment) => environment !== null);
  const names = new Map<string, string>();
  for (const project of new Set(environments.map((environment) => environment.projectId))) {
    for (const app of await listApps(client, project, signal)) names.set(app.id, app.slug);
    for (const stage of await listStages(client, project, signal)) names.set(stage.id, stage.slug);
  }
  for (const project of projects) names.set(project.id, project.slug);
  const named = (id: string) => names.get(id) ?? id;
  const where = new Map(
    items.map((item, index) => {
      const environment = found[index];
      return [
        item.environmentId,
        environment
          ? {
              environment: `${named(environment.projectId)} / ${named(environment.appId)} / ${named(environment.stageId)}`,
              target: environment.placement.name,
            }
          : { environment: item.environmentId, target: item.targetId },
      ];
    }),
  );
  return { items, where, projects, nextCursor: cursor ?? null };
}

function Offerings({ controlPlane }: { controlPlane: DeployControlPlane }) {
  const [read, setRead] = useState<Read | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pages, setPages] = useState(1);
  const [revision, setRevision] = useState(0);
  const [registering, setRegistering] = useState(false);
  const register = useRef<HTMLButtonElement | null>(null);
  const reload = useCallback(() => setRevision((n) => n + 1), []);

  useEffect(() => {
    const control = new AbortController();
    readOfferings(controlPlane, pages, control.signal).then(
      (next) => {
        setRead(next);
        setError(null);
      },
      (cause: unknown) => {
        if (!control.signal.aborted) setError(deployRefusalWords(cause));
      },
    );
    return () => control.abort();
  }, [controlPlane, pages, revision]);

  const closeRegistration = () => {
    setRegistering(false);
    register.current?.focus();
  };

  const failure = error && (
    <div className="space-y-1">
      <p role="alert" className="whitespace-pre-wrap text-xs text-destructive">
        {error}
      </p>
      <Button size="xs" variant="outline" onClick={reload}>
        Try again
      </Button>
    </div>
  );
  if (!read) return failure || <p className="text-xs text-muted-foreground">Reading need offerings…</p>;
  return (
    <div className="min-w-0 space-y-3 text-xs">
      {failure}
      <div className="flex gap-2">
        <Button ref={register} size="xs" aria-expanded={registering} onClick={() => setRegistering(!registering)}>
          Register offering
        </Button>
        <Button size="xs" variant="outline" onClick={reload}>
          Refresh
        </Button>
      </div>
      {registering && (
        <RegisterOfferingForm
          controlPlane={controlPlane}
          projects={read.projects}
          onRegistered={() => {
            closeRegistration();
            reload();
          }}
          onCancel={closeRegistration}
        />
      )}
      {read.items.length === 0 ? (
        <p className="text-muted-foreground">
          No need offerings yet. An offering is a provisioner&apos;s environment registered under a name: apps pick it for a need, such
          as a database, in place of values typed by hand.{" "}
          <a className="underline" href={DOCS} target="_blank" rel="noreferrer">
            Read about need offerings
          </a>
        </p>
      ) : (
        <ul className="space-y-2" aria-label="Need offerings">
          {read.items.map((offering) => (
            <Offering
              key={offering.id}
              controlPlane={controlPlane}
              offering={offering}
              where={read.where.get(offering.environmentId)!}
              projects={read.projects}
              onChanged={reload}
            />
          ))}
        </ul>
      )}
      {read.nextCursor !== null && (
        <Button size="xs" variant="outline" onClick={() => setPages(pages + 1)}>
          Show more offerings
        </Button>
      )}
    </div>
  );
}

function Offering({
  controlPlane,
  offering,
  where,
  projects,
  onChanged,
}: {
  controlPlane: DeployControlPlane;
  offering: NeedOffering;
  where: Where;
  projects: readonly Project[];
  onChanged: () => void;
}) {
  const { client } = controlPlane;
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const change = useRef<HTMLButtonElement | null>(null);
  const closed = offering.allowedProjectIds?.length === 0;

  const write = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setRefusal(null);
    try {
      await work();
      setEditing(false);
      change.current?.focus();
    } catch (cause) {
      setRefusal(deployRefusalWords(cause));
    } finally {
      setBusy(false);
      // Read again whatever came of it: another admin may have changed or removed it.
      onChanged();
    }
  };
  const path = { offering: offering.id };
  const facts: [string, string][] = [
    ["Environment", where.environment],
    ["Target", where.target],
    ["Type", offering.type ? needTypeWords(offering.type) : "not answered yet"],
    ["Version", offering.version ?? "not answered yet"],
    ["Features", offering.features ? offering.features.join(", ") || "none" : "not answered yet"],
    ["Projects", accessWords(offering.allowedProjectIds, projects)],
    ["New claims", closed ? "closed" : "open"],
    ["Availability", offering.available ? "available" : "unavailable"],
    ...(offering.message ? ([["Message", offering.message]] as [string, string][]) : []),
  ];

  return (
    <li className="space-y-1 rounded border border-zinc-200 p-2 dark:border-zinc-800" aria-label={`Offering ${offering.name}`}>
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-mono font-semibold">{offering.name}</span>
        <span className="flex-1" />
        {busy && <Loader2 className="size-3 animate-spin" />}
        <Button
          ref={change}
          size="xs"
          variant="outline"
          aria-expanded={editing}
          aria-label={`Change projects of ${offering.name}`}
          onClick={() => setEditing(!editing)}
        >
          Change projects
        </Button>
        <AlertDialog>
          <AlertDialogTrigger asChild>
            <Button size="xs" variant="ghost" disabled={busy} aria-label={`Delete offering ${offering.name}`}>
              Delete
            </Button>
          </AlertDialogTrigger>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Delete offering {offering.name}?</AlertDialogTitle>
              <AlertDialogDescription>
                No app can pick it any more. The provisioner&apos;s environment keeps running. An offering that still holds claims is
                not deleted.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction variant="destructive" onClick={() => void write(() => client.call("deleteNeedOffering", { path }))}>
                Delete
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
      <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-0.5">
        {facts.map(([term, value]) => (
          <div key={term} className="contents">
            <dt className="text-muted-foreground">{term}</dt>
            <dd className="break-words">{value}</dd>
          </div>
        ))}
      </dl>
      {refusal && (
        <p role="alert" className="whitespace-pre-wrap break-words text-destructive">
          {refusal}
        </p>
      )}
      {editing && (
        <ProjectAccessForm
          name={offering.name}
          initial={offering.allowedProjectIds}
          projects={projects}
          busy={busy}
          onSave={(allowedProjectIds) => void write(() => client.call("updateNeedOffering", { path, body: { allowedProjectIds } }))}
        />
      )}
    </li>
  );
}
