import { useEffect, useState } from "react";
import { ARCHITECTURE_FILE, ARCHITECTURE_TARGET_FILE, type ArchitectureFileRole } from "../../architecture/architecture-files";
import { MODULE_FILES } from "../../architecture/architecture-marks";
import { readArchitecture, type ArchitectureRead } from "../../architecture/read-architecture";
import { DirectoryNotFoundError } from "../../loader/adapters/directory-not-found";
import type { WorkspaceChanges } from "../../loader/observed-workspace-adapter";
import { pathBasename, pathDirname, pathJoin } from "../../loader/paths";
import type { DirEntry } from "../../model";

export interface ArchitectureWorkspaceAccess {
  readFile: (path: string) => Promise<string>;
  listDir: (path: string) => Promise<DirEntry[]>;
  changes: WorkspaceChanges;
}

export async function existing(paths: readonly string[], listDir: ArchitectureWorkspaceAccess["listDir"]) {
  const directories = [...new Set(paths.map(pathDirname))];
  const found = new Set<string>();
  await Promise.all(
    directories.map(async (directory) => {
      let entries: DirEntry[];
      try {
        entries = await listDir(directory);
      } catch (error) {
        // Nothing is in a directory that is not there.
        if (error instanceof DirectoryNotFoundError) return;
        throw error;
      }
      for (const entry of entries) if (!entry.isDirectory) found.add(pathJoin(directory, entry.name));
    }),
  );
  return new Set(paths.filter((path) => found.has(path)));
}

export const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Moves whenever anything in the workspace is written, so what was read is read again. */
export function useWorkspaceRevision(changes: WorkspaceChanges): number {
  const [revision, setRevision] = useState(0);
  useEffect(() => changes.subscribe(() => setRevision((n) => n + 1)), [changes]);
  return revision;
}

export interface Companion {
  /** The other file of the pair: null where there is none, undefined while unread. */
  read: ArchitectureRead | null | undefined;
  path: string;
  error: string | null;
}

export function useCompanionFile(
  filePath: string,
  role: ArchitectureFileRole,
  revision: number,
  { readFile, listDir }: ArchitectureWorkspaceAccess,
): Companion {
  const path = pathJoin(pathDirname(filePath), role === "target" ? ARCHITECTURE_FILE : ARCHITECTURE_TARGET_FILE);
  const [read, setRead] = useState<ArchitectureRead | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      const present = await existing([path], listDir);
      return present.has(path) ? readArchitecture(await readFile(path)) : null;
    };
    load().then(
      (result) => {
        if (cancelled) return;
        setRead(result);
        setError(null);
      },
      (failure) => {
        if (cancelled) return;
        setRead(null);
        setError(`${pathBasename(path)}: ${messageOf(failure)}`);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [path, revision, readFile, listDir]);

  return { read, path, error };
}

/** Which of `paths` are files; null until first looked for. */
export function useExistingFiles(
  paths: readonly string[],
  revision: number,
  listDir: ArchitectureWorkspaceAccess["listDir"],
): { files: ReadonlySet<string> | null; error: string | null } {
  const [files, setFiles] = useState<ReadonlySet<string> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = paths.join("\0");

  useEffect(() => {
    let cancelled = false;
    existing(key ? key.split("\0") : [], listDir).then(
      (found) => {
        if (cancelled) return;
        setFiles(found);
        setError(null);
      },
      (failure) => {
        if (!cancelled) setError(messageOf(failure));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [key, revision, listDir]);

  return { files, error };
}

/** The file another module's box opens: its target, else what it is, else its
 *  manifest; null where the directory holds no module. */
export function moduleFileToOpen(directory: string, files: ReadonlySet<string>): string | null {
  return MODULE_FILES.map((name) => pathJoin(directory, name)).find((path) => files.has(path)) ?? null;
}
