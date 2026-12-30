import { useEffect, useMemo, useState, type ComponentType, type ReactNode } from "react";
import { architectureFileRole } from "../../architecture/architecture-files";
import { architectureMarks, filesToLookFor } from "../../architecture/architecture-marks";
import { compareArchitectures, type Comparison } from "../../architecture/compare-architecture";
import { readArchitecture, type Architecture } from "../../architecture/read-architecture";
import { useFileBuffer } from "../../hooks/useFileBuffer";
import { pathBasename, pathDirname, pathJoin } from "../../loader/paths";
import { Button } from "../ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../ui/tabs";
import type { SourceEditorProps } from "./ArchitectureSourceEditor";
import { ArchitectureView, differenceSummary } from "./ArchitectureView";
import {
  moduleFileToOpen,
  useCompanionFile,
  useExistingFiles,
  useWorkspaceRevision,
  type ArchitectureWorkspaceAccess,
} from "./use-architecture-workspace";

/** Where the user is in one architecture file's tab, kept while other tabs are open. */
export interface ArchitectureTabState {
  view: "architecture" | "source";
  context: string | null;
  rule: string | null;
}

export const INITIAL_ARCHITECTURE_TAB_STATE: ArchitectureTabState = {
  view: "architecture",
  context: null,
  rule: null,
};

/** A target as the tab holds it, for what is done with it from above its view. */
export interface TargetFile {
  filePath: string;
  /** The text as edited, saved or not. */
  text: string;
  /** Whether its YAML parses. */
  parses: boolean;
  /** Writes an edit the autosave still holds, so the file holds `text`. */
  flush: () => Promise<void>;
}

export interface ArchitectureTabProps extends ArchitectureWorkspaceAccess {
  /** An `architecture.yaml` or `architecture.desired.yaml`. Mount one tab per file. */
  filePath: string;
  saveFile: (path: string, text: string) => Promise<void>;
  readOnly: boolean;
  state: ArchitectureTabState;
  onStateChange: (state: ArchitectureTabState) => void;
  onOpenFile: (path: string) => void;
  sourceEditor: ComponentType<SourceEditorProps>;
  /** What stands at the top of a target's tab, over either view. */
  renderTargetHeader?: (target: TargetFile) => ReactNode;
  /** Takes this tab's `flush` while it is mounted; answers how to take it back. */
  registerFlush?: (flush: () => Promise<void>) => () => void;
  /** Asks the agent to change one item of a target; absent where it cannot. */
  onRequestChange?: (prompt: string) => void;
}

const NOTHING: Comparison["differences"] = new Map();

// Radix marks the active tab `data-state="active"`, which the shared trigger's
// `data-active:` styles do not match.
const VIEW_TRIGGER =
  "text-xs data-[state=active]:bg-background data-[state=active]:font-semibold data-[state=active]:text-foreground data-[state=active]:shadow-sm dark:data-[state=active]:border-input dark:data-[state=active]:bg-input/30 dark:data-[state=active]:text-foreground";

/** The tab of an architecture file: the module drawn, and its text. Both views
 *  show one buffer, so an edit not yet saved is drawn too. */
export function ArchitectureTab({
  filePath,
  readFile,
  saveFile,
  listDir,
  changes,
  readOnly,
  state,
  onStateChange,
  onOpenFile,
  sourceEditor: SourceEditor,
  renderTargetHeader,
  registerFlush,
  onRequestChange,
}: ArchitectureTabProps) {
  const role = architectureFileRole(filePath) ?? "current";
  const directory = pathDirname(filePath);
  const buffer = useFileBuffer(filePath, readFile, saveFile, { changes });
  const revision = useWorkspaceRevision(changes);
  const companion = useCompanionFile(filePath, role, revision, { readFile, listDir, changes });
  useEffect(() => registerFlush?.(buffer.flush), [registerFlush, buffer.flush]);
  const own = useMemo(() => [filePath], [filePath]);
  const { files: stored } = useExistingFiles(own, revision, listDir);

  const read = useMemo(() => (buffer.text === null ? null : readArchitecture(buffer.text)), [buffer.text]);
  const architecture = read?.ok ? read.architecture : null;
  // What a target is compared with: the built module, where its file parses.
  const built: Architecture | null = role === "target" && companion.read?.ok ? companion.read.architecture : null;
  const comparison = useMemo<Comparison | null>(() => {
    if (!architecture) return null;
    return built ? compareArchitectures(architecture, built) : { differences: NOTHING, merged: architecture };
  }, [architecture, built]);

  const look = useMemo(
    () => (comparison ? filesToLookFor(comparison.merged, directory) : []),
    [comparison, directory],
  );
  const { files, error: lookError } = useExistingFiles(look, revision, listDir);
  const marks = useMemo(
    () =>
      architecture
        ? architectureMarks({
            architecture,
            directory,
            built: role === "target" ? built : undefined,
            // A target's marks wait for the file they are judged against.
            files: role === "target" && companion.read === undefined ? null : files,
          })
        : new Map(),
    [architecture, built, companion.read, directory, files, role],
  );

  const openModule = (location: string) => {
    const file = files && moduleFileToOpen(pathJoin(directory, location), files);
    return file ? () => onOpenFile(file) : null;
  };

  const [reveal, setReveal] = useState<SourceEditorProps["reveal"]>(null);
  // Mounted once first shown, and kept: its undo history and cursor survive the other view.
  const [sourceShown, setSourceShown] = useState(state.view === "source");
  useEffect(() => {
    if (state.view === "source") setSourceShown(true);
  }, [state.view]);

  let standing: string | undefined;
  if (role === "target") {
    if (companion.read === null && !companion.error) standing = "New: nothing is built yet to compare with.";
    else if (companion.read && !companion.read.ok) {
      standing = "architecture.yaml does not parse, so nothing is compared.";
    } else if (built && comparison) standing = `Against what is built: ${differenceSummary(comparison.differences)}.`;
  } else if (companion.read) standing = "A change to this module is proposed.";

  const header =
    role === "target" && buffer.text !== null
      ? renderTargetHeader?.({ filePath, text: buffer.text, parses: !!read?.ok, flush: buffer.flush })
      : null;
  const problem = companion.error ?? lookError ?? (buffer.text !== null ? buffer.error : null);

  if (buffer.text === null) {
    // Discarded, or moved onto architecture.yaml by the build that finished it.
    const gone = buffer.error && stored && !stored.has(filePath);
    return (
      <div className="flex h-full flex-1 flex-col items-center justify-center gap-2 px-6 text-center text-sm">
        {gone ? (
          <>
            <p className="text-muted-foreground">This file is not there any more.</p>
            {role === "target" && companion.read && (
              <Button variant="outline" size="sm" onClick={() => onOpenFile(companion.path)}>
                Show architecture.yaml
              </Button>
            )}
          </>
        ) : buffer.error ? (
          <p role="alert" className="text-destructive">
            {buffer.error}
          </p>
        ) : (
          <p className="text-muted-foreground">Loading…</p>
        )}
      </div>
    );
  }

  return (
    <Tabs
      value={state.view}
      onValueChange={(view) => onStateChange({ ...state, view: view as ArchitectureTabState["view"] })}
      className="flex h-full min-w-0 flex-1 flex-col gap-0 overflow-hidden bg-background"
    >
      <div className="flex min-h-8 shrink-0 items-center gap-2 border-b border-zinc-200 dark:border-zinc-800 px-3 py-1">
        <TabsList aria-label={`Views of ${pathBasename(filePath)}`} className="!h-7">
          <TabsTrigger value="architecture" className={VIEW_TRIGGER}>
            Architecture
          </TabsTrigger>
          <TabsTrigger value="source" className={VIEW_TRIGGER}>
            Source
          </TabsTrigger>
        </TabsList>
      </div>
      {header}
      {problem && (
        <p role="alert" className="shrink-0 border-b border-zinc-200 dark:border-zinc-800 bg-destructive/10 px-3 py-1 text-xs text-destructive">
          {problem}
        </p>
      )}
      <TabsContent value="architecture" className="flex min-h-0 flex-col data-[state=inactive]:hidden">
        {read && !read.ok ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
            <p className="text-sm font-medium">This file does not parse</p>
            <p className="max-w-md text-xs text-muted-foreground">
              Line {read.line}, column {read.column}: {read.message}
            </p>
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setReveal({ line: read.line, column: read.column, nonce: (reveal?.nonce ?? 0) + 1 });
                onStateChange({ ...state, view: "source" });
              }}
            >
              Show in Source
            </Button>
          </div>
        ) : comparison ? (
          <div className="min-h-0 flex-1">
            <ArchitectureView
              architecture={comparison.merged}
              differences={comparison.differences}
              marks={marks}
              context={state.context}
              rule={state.rule}
              onShow={(context, rule) => onStateChange({ ...state, context, rule })}
              openModule={openModule}
              standing={standing}
              onRequestChange={role === "target" ? onRequestChange : undefined}
              onOpenTarget={
                role === "current" && companion.read ? () => onOpenFile(companion.path) : undefined
              }
            />
          </div>
        ) : null}
      </TabsContent>
      {(sourceShown || state.view === "source") && (
        <TabsContent value="source" forceMount className="relative min-h-0 data-[state=inactive]:hidden">
          <SourceEditor
            filePath={filePath}
            text={buffer.text}
            onChange={buffer.change}
            readOnly={readOnly}
            reveal={reveal}
          />
        </TabsContent>
      )}
    </Tabs>
  );
}
