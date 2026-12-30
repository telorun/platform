import { useEffect, useMemo, useState } from "react";
import { architectureFileRole } from "../../architecture/architecture-files";
import { readArchitecture, type ArchitectureRead } from "../../architecture/read-architecture";
import {
  importedDirectories,
  workspaceLinks,
  workspaceModules,
  type ManifestModule,
} from "../../architecture/workspace-map";
import { isWorkspaceModule } from "../../loader";
import type { FileNode } from "../../loader/file-tree";
import { pathBasename } from "../../loader/paths";
import type { Workspace } from "../../model";
import { existing, messageOf, type ArchitectureWorkspaceAccess } from "./use-architecture-workspace";

const filesOf = (nodes: readonly FileNode[]): string[] =>
  nodes.flatMap((node) => (node.isDirectory ? filesOf(node.children ?? []) : [node.path]));

function manifestModules(workspace: Workspace): ManifestModule[] {
  const root = workspace.rootDir.replace(/\/+$/, "");
  const paths = new Map(
    [...workspace.modules.keys()]
      .filter((path) => isWorkspaceModule(workspace, path) && pathBasename(path) === "telo.yaml")
      .map((path) => [path, path.slice(root.length + 1).replace(/\/?telo\.yaml$/, "")]),
  );
  return [...paths].map(([path, directory]) => {
    const manifest = workspace.modules.get(path)!;
    return {
      directory,
      name: manifest.metadata.name,
      type: manifest.kind === "Application" ? "application" : "library",
      imports: importedDirectories(path, workspace.importGraph, paths),
    };
  });
}

/** The workspace's modules with their architecture files, and the map joining
 *  them. Read again when an architecture file is written, or a directory above
 *  one, or the whole workspace was. */
export function useWorkspaceArchitecture(
  workspace: Workspace | null,
  fileTree: readonly FileNode[],
  { readFile, listDir, changes }: ArchitectureWorkspaceAccess,
) {
  const [revision, setRevision] = useState(0);
  const root = workspace ? workspace.rootDir.replace(/\/+$/, "") : "";
  const paths = useMemo(() => filesOf(fileTree).filter((path) => architectureFileRole(path)), [fileTree]);
  const key = paths.join("\0");
  const [reads, setReads] = useState<ReadonlyMap<string, ArchitectureRead>>(new Map());
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const files = key ? key.split("\0") : [];
    return changes.subscribe((change) => {
      const touches =
        change.kind === "workspace" ||
        change.paths.some(
          (path) => architectureFileRole(path) || files.some((file) => file.startsWith(`${path}/`)),
        );
      if (touches) setRevision((n) => n + 1);
    });
  }, [key, changes]);

  useEffect(() => {
    let cancelled = false;
    const files = key ? key.split("\0") : [];
    // The list of files is the tree's, which follows a delete a moment later.
    const load = async () => {
      const present = await existing(files, listDir);
      return Promise.all(
        [...present].map(
          async (path) => [path.slice(root.length + 1), readArchitecture(await readFile(path))] as const,
        ),
      );
    };
    load().then(
      (found) => {
        if (cancelled) return;
        setReads(new Map(found));
        setError(null);
      },
      (failure) => {
        if (!cancelled) setError(messageOf(failure));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [key, root, revision, readFile, listDir]);

  return useMemo(() => {
    const manifests = workspace ? manifestModules(workspace) : [];
    const modules = workspace ? workspaceModules(manifests, reads) : [];
    return { modules, graph: workspaceLinks(modules, manifests), error };
  }, [workspace, reads, error]);
}
