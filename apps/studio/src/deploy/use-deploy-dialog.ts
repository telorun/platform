import { isTauri } from "@tauri-apps/api/core";
import type { DeploymentEvent, Environment, Project } from "@telorun/deploy-protocol";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { slugFrom, slugProblem } from "../cloud/new-project";
import { DirectoryNotFoundError } from "../loader/adapters/directory-not-found";
import { pathDirname, pathJoin } from "../loader/paths";
import type { Workspace, WorkspaceAdapter } from "../model";
import type { DeployControlPlane, DeployHosts } from "./control-planes";
import {
  chooseDeployTelo,
  deployEnvironments,
  deployMarkerEdit,
  readDeployBlock,
  sameControlPlane,
  writeDeployMarker,
  type DeployEnvironment,
} from "./deploy-block";
import { locateDiagnostics, locatedWords } from "./source-diagnostics";
import { isolationOf } from "./deploy-isolation";
import { deployRefusalWords } from "./deploy-refusals";
import {
  findApp,
  listApps,
  listProjects,
  listStages,
  planDeploy,
  ProjectSlugTaken,
  type DeployDestination,
  type DeployPlan,
} from "./deploy-flow";
import { runDeploy, succeeded, type DeployOutcome } from "./deploy-run";
import { applicationPathIn, findMarker, type MarkerFile } from "./marker-file";
import { packWorkspaceSource, type SourceReader, type WorkspaceSource } from "./workspace-source";
import { commitOf, dirtyWords, provenanceOf, readGitState, type WorkspaceCommit } from "./workspace-commit";

/** What the editor hands the dialog about the application being deployed. */
export interface DeployContext {
  application: { name: string; version?: string; manifestPath: string };
  workspace: Workspace;
  rootDir: string;
  /** How the open workspace is stored; only a desktop folder has a commit to record. */
  storage: "folder" | "browser" | "cloud";
  adapter: () => WorkspaceAdapter | null;
  /** The telo version the module is edited against, when it has one. */
  editedTelo: string | undefined;
}

export const OTHER = "other";
/** The project select's choice of a project to make; no project's id. */
export const NEW_PROJECT = "new";

/** The host's projects, listed where the marker names none. */
type ProjectList =
  | { status: "reading" }
  | { status: "ready"; projects: readonly Project[] }
  | { status: "failed"; message: string };

/** What the dialog shows and asks of the project a deploy goes to. */
export type ProjectField =
  /** The marker names it; `name` is null until the host answers. */
  | { kind: "named"; id: string; name: string | null }
  | { kind: "reading" }
  | { kind: "failed"; message: string }
  | {
      kind: "unnamed";
      projects: readonly Project[];
      /** A project's id, `NEW_PROJECT`, or empty while none is chosen. */
      choice: string;
      /** Why this sign-in makes no project here; null where it may. */
      createRefusal: string | null;
      /** The form of a new project, asked for where one is being made. */
      form: { name: string; slug: string; slugError: string | null } | null;
      /** Why Deploy waits for the project; null where it does not, or the form says why. */
      waiting: string | null;
    };

/** A Select's value may not be empty, and a stage may be called anything `OTHER` or another choice is. */
const environmentKey = (stage: string | null): string => (stage === null ? "default" : `stage:${stage}`);

/** The context by what it says: the editor makes another object at every render, and each effect here starts over at a
 *  new one, which would end the progress of a deploy that is running. */
function useSteadyContext(given: DeployContext | null): Omit<DeployContext, "workspace" | "editedTelo"> | null {
  const latest = useRef(given);
  useEffect(() => {
    latest.current = given;
  }, [given]);
  const present = given !== null;
  const { name, version, manifestPath } = given?.application ?? { name: "", version: undefined, manifestPath: "" };
  const rootDir = given?.rootDir ?? "";
  const storage = given?.storage ?? "browser";
  return useMemo(
    () =>
      present
        ? {
            application: { name, manifestPath, ...(version !== undefined ? { version } : {}) },
            rootDir,
            storage,
            adapter: () => latest.current?.adapter() ?? null,
          }
        : null,
    [present, name, version, manifestPath, rootDir, storage],
  );
}

export interface EnvironmentChoice extends DeployEnvironment {
  key: string;
}

export type BuildState =
  | { status: "building" }
  | { status: "ready"; archive: WorkspaceSource; commit: WorkspaceCommit }
  | { status: "refused"; message: string };

export type ReadPlan =
  | { status: "ready"; plan: DeployPlan; isolated: boolean | null }
  | { status: "failed"; message: string };

/** `last` is what was read before the destination changed: shown until the next is read, never deployed. */
export type PlanState = { status: "idle" } | { status: "reading"; last: ReadPlan | null } | ReadPlan;

function lastRead(state: PlanState): ReadPlan | null {
  if (state.status === "idle") return null;
  return state.status === "reading" ? state.last : state;
}

export type RunState =
  | { status: "idle" }
  | { status: "running"; lines: string[] }
  | { status: "done"; lines: string[]; outcome: DeployOutcome }
  | { status: "failed"; lines: string[]; message: string };

/** The other environments of the destination's control plane a deploy can copy from. */
export interface FromChoice {
  key: string;
  label: string;
  stage: string | null;
  project: string | null;
}

function adapterSource(adapter: WorkspaceAdapter): SourceReader {
  return { readBytes: (path) => adapter.readBytes(path), listDir: (path) => adapter.listDir(path) };
}

/** Whether `path` names a file, for the plan's check of the apps the project records. */
async function fileExists(adapter: WorkspaceAdapter, path: string): Promise<boolean> {
  try {
    return (await adapter.listDir(pathDirname(path))).some((entry) => entry.name === path.slice(path.lastIndexOf("/") + 1));
  } catch (error) {
    if (error instanceof DirectoryNotFoundError) return false;
    throw error;
  }
}

const messageOf = (error: unknown): string => deployRefusalWords(error);

export function useDeployDialog(given: DeployContext | null, open: boolean, hosts: DeployHosts) {
  const { controlPlanes, adminHosts } = hosts;
  const context = useSteadyContext(given);
  const [marker, setMarker] = useState<MarkerFile | null>(null);
  const [fatal, setFatal] = useState<string | null>(null);
  const [remoteStages, setRemoteStages] = useState<string[]>([]);
  const [selected, setSelected] = useState<string>(OTHER);
  const [other, setOther] = useState<{ controlPlane: string; stage: string }>({ controlPlane: "", stage: "" });
  // What the person chose and typed about the project; a choice holds for the server it was made at.
  const [choice, setChoice] = useState<{ controlPlane: string; project: string } | null>(null);
  const [typed, setTyped] = useState<{ name: string; slug: string | null }>({ name: "", slug: null });
  const [refusedSlugs, setRefusedSlugs] = useState<readonly { controlPlane: string; slug: string }[]>([]);
  const [listing, setListing] = useState<{ entry: DeployControlPlane; list: ProjectList } | null>(null);
  const [listReads, setListReads] = useState(0);
  const [from, setFrom] = useState<string | null>(null);
  const [build, setBuild] = useState<BuildState>({ status: "building" });
  const [planState, setPlanState] = useState<PlanState>({ status: "idle" });
  const [run, setRun] = useState<RunState>({ status: "idle" });
  const abort = useRef<AbortController | null>(null);

  const block = useMemo(() => readDeployBlock(marker?.text ?? null), [marker]);
  const appDir = context ? pathDirname(context.application.manifestPath) : null;
  const appPath = marker && appDir ? applicationPathIn(marker, appDir) : null;

  // The marker, read on open.
  useEffect(() => {
    if (!open || !context || !appDir) return;
    let live = true;
    setMarker(null);
    setFatal(null);
    setRun({ status: "idle" });
    setFrom(null);
    setChoice(null);
    setTyped({ name: "", slug: null });
    setRefusedSlugs([]);
    setListing(null);
    const adapter = context.adapter();
    if (!adapter) {
      setFatal("The workspace is not open.");
      return;
    }
    findMarker(adapter, context.rootDir, appDir).then(
      (found) => {
        if (live) setMarker(found);
      },
      (error: unknown) => {
        if (live) setFatal(messageOf(error));
      },
    );
    return () => {
      live = false;
    };
  }, [open, context, appDir]);

  const clientOf = useCallback(
    (address: string): DeployControlPlane | null => controlPlanes.find((entry) => sameControlPlane(entry.address, address)) ?? null,
    [controlPlanes],
  );

  // The block's project's stages at its control plane join the marker's own.
  useEffect(() => {
    setRemoteStages([]);
    const settings = block.settings;
    if (!open || !settings || block.problems.length > 0) return;
    const entry = clientOf(settings.controlPlane);
    if (!entry || !settings.project) return;
    const control = new AbortController();
    listStages(entry.client, settings.project, control.signal).then(
      (stages) => setRemoteStages(stages.map((stage) => stage.slug)),
      (error: unknown) => {
        if (!control.signal.aborted) setFatal(messageOf(error));
      },
    );
    return () => control.abort();
  }, [open, block, clientOf]);

  const environments = useMemo<EnvironmentChoice[]>(
    () => deployEnvironments(block.settings, remoteStages).map((env) => ({ ...env, key: environmentKey(env.stage) })),
    [block.settings, remoteStages],
  );

  // A marker with an environment starts on its first; one without, on "other".
  useEffect(() => {
    if (!open || marker === null) return;
    setSelected(environments.length > 0 ? environments[0]!.key : OTHER);
    setOther((prev) => ({ controlPlane: prev.controlPlane || controlPlanes[0]?.address || "", stage: prev.stage }));
    // Chosen when the marker is read, not again as the list of stages arrives.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, marker]);

  const target = useMemo<DeployEnvironment | null>(() => {
    if (selected !== OTHER) return environments.find((candidate) => candidate.key === selected) ?? null;
    if (other.controlPlane === "") return null;
    const stage = other.stage.trim() === "" ? null : other.stage.trim();
    const settings = block.settings;
    const project =
      settings !== undefined && sameControlPlane(settings.controlPlane, other.controlPlane)
        ? (stage !== null ? settings.stages[stage]?.project : undefined) ?? settings.project ?? null
        : null;
    return { stage, controlPlane: other.controlPlane, project, mapped: false };
  }, [selected, environments, other, block.settings]);

  const chosen = target && choice && sameControlPlane(choice.controlPlane, target.controlPlane) ? choice.project : "";
  // The marker's project, else the one chosen; null where none is, or a new one is being made.
  const destination = useMemo<{ env: DeployEnvironment; project: string | null } | null>(
    () => (target ? { env: target, project: target.project ?? (chosen !== "" && chosen !== NEW_PROJECT ? chosen : null) } : null),
    [target, chosen],
  );

  const destinationClient = destination ? clientOf(destination.env.controlPlane) : null;

  // The host's projects, read where the marker names none.
  const listedAt = target && target.project === null ? destinationClient : null;
  useEffect(() => {
    if (!open || !listedAt) return;
    const control = new AbortController();
    listProjects(listedAt.client, control.signal).then(
      (projects) => {
        if (!control.signal.aborted) setListing({ entry: listedAt, list: { status: "ready", projects } });
      },
      (error: unknown) => {
        if (!control.signal.aborted) setListing({ entry: listedAt, list: { status: "failed", message: messageOf(error) } });
      },
    );
    return () => control.abort();
  }, [open, listedAt, listReads]);
  const list: ProjectList = listing && listing.entry === listedAt ? listing.list : { status: "reading" };

  const createRefusal = !listedAt
    ? null
    : !listedAt.client.supports("projects.create")
      ? `${listedAt.name} does not create projects.`
      : !adminHosts.includes(listedAt)
        ? "Your sign-in does not allow creating projects."
        : null;
  // With no project there, there is nothing to choose: only the name is asked for.
  const making = list.status === "ready" && createRefusal === null && (list.projects.length === 0 || chosen === NEW_PROJECT);
  const name = typed.name.trim();
  const slug = typed.slug ?? slugFrom(typed.name);
  const taken =
    (list.status === "ready" && list.projects.some((project) => project.slug === slug)) ||
    refusedSlugs.some((refused) => refused.slug === slug && listedAt !== null && sameControlPlane(refused.controlPlane, listedAt.address));
  const slugError =
    name === "" && typed.slug === null ? null : (slugProblem(slug) ?? (taken ? `The slug ${slug} is taken.` : null));
  const named = making && name !== "" && slugError === null;
  const newProject = useMemo(() => (named ? { name: name.slice(0, 100), slug } : null), [named, name, slug]);

  // The archive, built once per open.
  useEffect(() => {
    if (!open || !context || marker === null) return;
    let live = true;
    setBuild({ status: "building" });
    void (async () => {
      try {
        const adapter = context.adapter();
        if (!adapter) throw new Error("The workspace is not open.");
        const archive = await packWorkspaceSource({
          rootDir: context.rootDir,
          entry: context.application.manifestPath,
          reader: adapterSource(adapter),
        });
        const git = context.storage === "folder" && isTauri() ? await readGitState(context.rootDir, archive.sources) : null;
        if (live) setBuild({ status: "ready", archive, commit: commitOf(git) });
      } catch (error) {
        if (live) setBuild({ status: "refused", message: messageOf(error) });
      }
    })();
    return () => {
      live = false;
    };
  }, [open, context, marker, block.telo, appPath]);

  // The other environments a deploy can copy from: those of the destination's control plane.
  const fromChoices = useMemo<FromChoice[]>(() => {
    if (!destination) return [];
    return environments
      .filter(
        (env) =>
          sameControlPlane(env.controlPlane, destination.env.controlPlane) &&
          !(env.stage === destination.env.stage && (env.project ?? null) === (destination.project ?? null)),
      )
      .map((env) => ({ key: env.key, label: env.stage ?? "default stage", stage: env.stage, project: env.project }));
  }, [environments, destination]);

  // What a deploy would create, read without sending anything that changes.
  useEffect(() => {
    if (
      !open ||
      !context ||
      !destinationClient ||
      !destination ||
      (destination.project === null && newProject === null) ||
      !appPath ||
      marker === null ||
      block.problems.length > 0
    ) {
      setPlanState({ status: "idle" });
      return;
    }
    const control = new AbortController();
    setPlanState((prev) => ({ status: "reading", last: lastRead(prev) }));
    const adapter = context.adapter();
    const markerDir = pathDirname(marker.path);
    const wanted: DeployDestination = { stage: destination.env.stage, project: destination.project };
    void (async () => {
      try {
        const plan = await planDeploy(destinationClient.client, {
          destination: wanted,
          application: { name: context.application.name, path: appPath },
          newProject: destination.project === null ? newProject : null,
          signal: control.signal,
          missingPaths: async (apps) => {
            if (!adapter) return [];
            const recorded = apps.flatMap((app) => (app.source.type === "workspace" && app.source.path !== null ? [app.source.path] : []));
            const missing: string[] = [];
            for (const path of recorded) if (!(await fileExists(adapter, pathJoin(markerDir, path, "telo.yaml")))) missing.push(path);
            return missing;
          },
        });
        const isolated = plan.environment ? await isolationOf(destinationClient.client, plan.environment.placement, control.signal) : null;
        if (!control.signal.aborted) setPlanState({ status: "ready", plan, isolated });
      } catch (error) {
        if (control.signal.aborted) return;
        setPlanState({ status: "failed", message: messageOf(error) });
      }
    })();
    return () => control.abort();
  }, [open, context, destinationClient, destination, newProject, appPath, marker, block.problems.length]);

  const plannedProject = lastRead(planState);
  const projectField: ProjectField | null = !destination || !destinationClient
    ? null
    : destination.env.project !== null
      ? {
          kind: "named",
          id: destination.env.project,
          name:
            plannedProject?.status === "ready" && plannedProject.plan.project?.id === destination.env.project
              ? plannedProject.plan.project.name
              : null,
        }
      : list.status !== "ready"
        ? list.status === "failed"
          ? { kind: "failed", message: list.message }
          : { kind: "reading" }
        : {
            kind: "unnamed",
            projects: list.projects,
            choice: chosen,
            createRefusal,
            form: making ? { name: typed.name, slug, slugError } : null,
            waiting: making
              ? newProject === null && slugError === null
                ? "Name the project to deploy."
                : null
              : destination.project === null && list.projects.length > 0
                ? "Choose a project."
                : null,
          };

  const telo = given ? chooseDeployTelo(block.telo, appPath, given.editedTelo) : null;

  const blocker: string | null = useMemo(() => {
    if (block.problems.length > 0) return `telo-workspace.yaml cannot be read for deploying:\n${block.problems.join("\n")}`;
    if (from === null) {
      if (destinationClient && !destinationClient.client.versionTypes.includes("source")) {
        return `${destinationClient.name} does not take source versions, which is how Studio deploys a workspace. Upgrade it to a release that serves them.`;
      }
      if (telo === null) {
        return "Nothing says which telo to deploy on: no engine is serving this module and telo-workspace.yaml has no `telo:`. Write `telo: <version>` there.";
      }
      if (build.status === "refused") return build.message;
      if (build.status === "ready" && build.commit.state === "dirty") return dirtyWords(build.commit);
    }
    return null;
  }, [block.problems, from, build, destinationClient, telo]);

  const deploy = useCallback(async (): Promise<void> => {
    if (!context || !destination || !destinationClient || planState.status !== "ready" || !marker || appPath === null) return;
    const control = new AbortController();
    abort.current = control;
    const lines: string[] = [];
    const push = (line: string) => {
      lines.push(line);
      setRun({ status: "running", lines: [...lines] });
    };
    setRun({ status: "running", lines: [] });
    try {
      let source: Parameters<typeof runDeploy>[0]["source"];
      if (from !== null) {
        const choice = fromChoices.find((candidate) => candidate.key === from);
        if (!choice) throw new Error("The stage to deploy from is gone.");
        source = await fromEnvironment(destinationClient, choice, destination.project ?? planState.plan.project?.id ?? null, context.application.name, appPath, control.signal);
      } else {
        if (build.status !== "ready") throw new Error("The archive is not ready.");
        source = {
          type: "workspace",
          version: { digest: build.archive.digest, bytes: build.archive.bytes, provenance: provenanceOf(build.commit, appPath) },
        };
      }
      const adapter = context.adapter();
      const writeMarker = async (projectId: string): Promise<void> => {
        const edit = deployMarkerEdit(block.settings, { controlPlane: destination.env.controlPlane, stage: destination.env.stage }, projectId);
        if (!edit || !adapter) return;
        const withTelo = block.telo === undefined && telo?.source === "the version edited against" ? { ...edit, telo: telo.version } : edit;
        await adapter.writeFile(marker.path, writeDeployMarker(marker.text, withTelo));
        push(`wrote ${marker.path.slice(context.rootDir.length).replace(/^\//, "") || marker.path}`);
      };
      const outcome = await runDeploy({
        client: destinationClient.client,
        plan: planState.plan,
        destination: { stage: destination.env.stage, project: destination.project },
        source,
        telo: telo?.version,
        writeMarker,
        report: push,
        onEvent: (event: DeploymentEvent) => push(`${event.status}${event.message ? `  ${event.message}` : ""}${event.code ? `  (${event.code})` : ""}`),
        signal: control.signal,
      });
      for (const diagnostic of locateDiagnostics(outcome.deployment.error)) push(locatedWords(diagnostic));
      setRun({ status: "done", lines, outcome });
    } catch (error) {
      if (error instanceof ProjectSlugTaken) {
        // Nothing was made: the form stays, refused at the slug, beside the projects as they are now.
        setRefusedSlugs((prev) => [...prev, { controlPlane: destination.env.controlPlane, slug: error.slug }]);
        setChoice({ controlPlane: destination.env.controlPlane, project: NEW_PROJECT });
        setListReads((reads) => reads + 1);
        setRun({ status: "idle" });
        return;
      }
      if (control.signal.aborted) {
        setRun({ status: "failed", lines, message: "Stopped following the deployment; it goes on where it was deployed." });
        return;
      }
      setRun({ status: "failed", lines, message: messageOf(error) });
    } finally {
      abort.current = null;
    }
  }, [context, destination, destinationClient, planState, marker, appPath, from, fromChoices, build, block, telo]);

  const stopFollowing = useCallback(() => abort.current?.abort(), []);

  return {
    controlPlanes,
    marker,
    block,
    fatal,
    environments,
    selected,
    select: setSelected,
    other,
    setOther,
    destination,
    destinationClient,
    appPath,
    build,
    from,
    setFrom,
    fromChoices,
    planState,
    shownPlan: lastRead(planState),
    projectField,
    chooseProject: (project: string) => {
      if (destination) setChoice({ controlPlane: destination.env.controlPlane, project });
    },
    setProjectName: (value: string) => setTyped((prev) => ({ ...prev, name: value })),
    setProjectSlug: (value: string) => setTyped((prev) => ({ ...prev, slug: value })),
    telo,
    blocker,
    run,
    deploy,
    stopFollowing,
    succeeded: run.status === "done" && succeeded(run.outcome.deployment),
  };
}

/** The environment a deploy copies from, with the project it lives in. */
async function fromEnvironment(
  entry: DeployControlPlane,
  choice: FromChoice,
  destinationProject: string | null,
  name: string,
  appPath: string,
  signal: AbortSignal,
): Promise<{ type: "environment"; project: Project; environment: Environment; stage: string | null }> {
  const projectId = choice.project ?? destinationProject;
  if (projectId === null) throw new Error(`${choice.label} names no project to deploy from.`);
  const project = (await entry.client.call("getProject", { path: { project: projectId }, signal })).body;
  const app = findApp(await listApps(entry.client, project.id, signal), { name, path: appPath });
  if (!app) throw new Error(`${name} is no app of project ${project.slug}, so there is nothing to deploy from.`);
  const { body } = await entry.client.call("lookup", { query: { project: project.id, stage: choice.stage ?? undefined, app: app.id }, signal });
  if (!body.environment) throw new Error(`${name} does not run in ${choice.label}.`);
  return { type: "environment", project, environment: body.environment, stage: body.stage?.slug ?? choice.stage };
}
