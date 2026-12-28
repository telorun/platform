import type { App, Environment, Project, Stage } from "@telorun/deploy-protocol";
import { Loader2 } from "lucide-react";
import { useEffect, useId, useState } from "react";

import type { DeployControlPlane } from "../../deploy/control-planes";
import { listApps, listStages, pages } from "../../deploy/deploy-flow";
import { deployRefusalWords } from "../../deploy/deploy-refusals";
import { Button } from "../ui/button";
import { Checkbox } from "../ui/checkbox";
import { Input } from "../ui/input";
import { RadioGroup, RadioGroupItem } from "../ui/radio-group";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "../ui/select";

/** Null for every project, empty for none. */
type AllowedProjects = readonly string[] | null;

export function accessWords(allowed: AllowedProjects, projects: readonly Project[]): string {
  if (allowed === null) return "all projects";
  if (allowed.length === 0) return "none";
  return allowed.map((id) => projects.find((project) => project.id === id)?.slug ?? id).join(", ");
}

type Scope = "all" | "some" | "none";

const SCOPES: readonly { value: Scope; label: string }[] = [
  { value: "all", label: "All projects" },
  { value: "some", label: "Some projects" },
  { value: "none", label: "None (closed to new claims)" },
];

interface Access {
  scope: Scope;
  chosen: readonly string[];
}

const accessOf = (allowed: AllowedProjects): Access => ({
  scope: allowed === null ? "all" : allowed.length === 0 ? "none" : "some",
  chosen: allowed ?? [],
});

const allowedOf = ({ scope, chosen }: Access): AllowedProjects => (scope === "all" ? null : scope === "none" ? [] : chosen);

const complete = ({ scope, chosen }: Access): boolean => scope !== "some" || chosen.length > 0;

/** Which projects may make new claims. */
function ProjectAccess({ value, projects, onChange }: { value: Access; projects: readonly Project[]; onChange: (next: Access) => void }) {
  const id = useId();
  return (
    <fieldset className="space-y-1">
      <legend className="mb-1 font-medium">Projects that may use it</legend>
      <RadioGroup value={value.scope} onValueChange={(scope) => onChange({ ...value, scope: scope as Scope })} aria-label="Projects that may use it">
        {SCOPES.map((scope) => (
          <div key={scope.value} className="flex items-center gap-1">
            <RadioGroupItem id={`${id}-${scope.value}`} value={scope.value} />
            <label htmlFor={`${id}-${scope.value}`}>{scope.label}</label>
          </div>
        ))}
      </RadioGroup>
      {value.scope === "some" && (
        <div className="max-h-32 space-y-1 overflow-y-auto">
          {projects.map((project) => (
            <div key={project.id} className="flex items-center gap-1">
              <Checkbox
                id={`${id}-${project.id}`}
                checked={value.chosen.includes(project.id)}
                onCheckedChange={(checked) =>
                  onChange({
                    ...value,
                    chosen: checked === true ? [...value.chosen, project.id] : value.chosen.filter((one) => one !== project.id),
                  })
                }
              />
              <label htmlFor={`${id}-${project.id}`}>{project.name}</label>
            </div>
          ))}
        </div>
      )}
    </fieldset>
  );
}

export function ProjectAccessForm({
  name,
  initial,
  projects,
  busy,
  onSave,
}: {
  name: string;
  initial: AllowedProjects;
  projects: readonly Project[];
  busy: boolean;
  onSave: (allowed: AllowedProjects) => void;
}) {
  const [access, setAccess] = useState(() => accessOf(initial));
  const there = (id: string) => projects.some((project) => project.id === id);
  // A project deleted since it was allowed has no checkbox and is not sent back.
  const value: Access = { ...access, chosen: access.chosen.filter(there) };
  return (
    <div className="space-y-2 border-t border-zinc-200 pt-2 dark:border-zinc-800">
      <ProjectAccess value={value} projects={projects} onChange={setAccess} />
      {initial?.some((id) => !there(id)) && (
        <p className="text-amber-700 dark:text-amber-300">A project no longer there is dropped when saved.</p>
      )}
      <p className="text-muted-foreground">Claims already made stay and keep working.</p>
      <Button size="xs" disabled={busy || !complete(value)} aria-label={`Save projects of ${name}`} onClick={() => onSave(allowedOf(value))}>
        Save
      </Button>
    </div>
  );
}

function Choice({
  label,
  value,
  options,
  disabled,
  onChange,
}: {
  label: string;
  value: string;
  options: readonly { value: string; label: string }[];
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  return (
    <div className="flex items-center gap-2">
      <span className="w-20">{label}</span>
      <Select value={value} onValueChange={onChange} disabled={disabled}>
        <SelectTrigger size="sm" className="min-w-56" aria-label={label}>
          <SelectValue placeholder="Choose" />
        </SelectTrigger>
        <SelectContent>
          {options.map((option) => (
            <SelectItem key={option.value} value={option.value}>
              {option.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

/** Registers the environment of a provisioner, picked by project, app and stage, under a name. */
export function RegisterOfferingForm({
  controlPlane,
  projects,
  onRegistered,
  onCancel,
}: {
  controlPlane: DeployControlPlane;
  projects: readonly Project[];
  onRegistered: () => void;
  onCancel: () => void;
}) {
  const { client } = controlPlane;
  const id = useId();
  const [project, setProject] = useState("");
  const [app, setApp] = useState("");
  const [environment, setEnvironment] = useState("");
  const [apps, setApps] = useState<App[]>([]);
  const [environments, setEnvironments] = useState<{ environments: Environment[]; stages: Stage[] }>({ environments: [], stages: [] });
  const [name, setName] = useState("");
  const [access, setAccess] = useState<Access>(() => accessOf(null));
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);

  useEffect(() => {
    if (project === "") return;
    const control = new AbortController();
    listApps(client, project, control.signal).then(setApps, (cause: unknown) => {
      if (!control.signal.aborted) setRefusal(deployRefusalWords(cause));
    });
    return () => control.abort();
  }, [client, project]);

  useEffect(() => {
    if (app === "") return;
    const control = new AbortController();
    const { signal } = control;
    Promise.all([
      pages(async (cursor) => (await client.call("listEnvironments", { path: { app }, query: { limit: 100, cursor }, signal })).body),
      listStages(client, project, signal),
    ]).then(
      ([found, stages]) => setEnvironments({ environments: found, stages }),
      (cause: unknown) => {
        if (!signal.aborted) setRefusal(deployRefusalWords(cause));
      },
    );
    return () => control.abort();
  }, [client, project, app]);

  const register = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      await client.call("createNeedOffering", {
        body: { name, environmentId: environment, allowedProjectIds: allowedOf(access) },
      });
      onRegistered();
    } catch (cause) {
      setRefusal(deployRefusalWords(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="space-y-2 rounded border border-zinc-200 p-2 dark:border-zinc-800"
      aria-label="Register offering"
      onSubmit={(event) => {
        event.preventDefault();
        void register();
      }}
    >
      <Choice
        label="Project"
        value={project}
        disabled={busy}
        options={projects.map((one) => ({ value: one.id, label: one.name }))}
        onChange={(next) => {
          setProject(next);
          setApp("");
          setApps([]);
          setEnvironment("");
          setRefusal(null);
        }}
      />
      <Choice
        label="App"
        value={app}
        disabled={busy || apps.length === 0}
        options={apps.map((one) => ({ value: one.id, label: one.name }))}
        onChange={(next) => {
          setApp(next);
          setEnvironment("");
          setEnvironments({ environments: [], stages: [] });
        }}
      />
      <Choice
        label="Environment"
        value={environment}
        disabled={busy || environments.environments.length === 0}
        options={environments.environments.map((one) => ({
          value: one.id,
          label: environments.stages.find((stage) => stage.id === one.stageId)?.name ?? one.stageId,
        }))}
        onChange={setEnvironment}
      />
      <div className="flex items-center gap-2">
        <label className="w-20" htmlFor={`${id}-name`}>
          Name
        </label>
        <Input
          id={`${id}-name`}
          className="h-7 w-56"
          value={name}
          maxLength={24}
          autoComplete="off"
          aria-describedby={`${id}-rule`}
          onChange={(event) => setName(event.target.value)}
        />
      </div>
      <p id={`${id}-rule`} className="text-muted-foreground">
        Lowercase letters, digits and hyphens, at most 24.
      </p>
      <ProjectAccess value={access} projects={projects} onChange={setAccess} />
      {refusal && (
        <p role="alert" className="whitespace-pre-wrap break-words text-destructive">
          {refusal}
        </p>
      )}
      <div className="flex gap-2">
        <Button size="xs" type="submit" disabled={busy || environment === "" || name === "" || !complete(access)}>
          {busy && <Loader2 className="animate-spin" />}
          Register
        </Button>
        <Button size="xs" type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
