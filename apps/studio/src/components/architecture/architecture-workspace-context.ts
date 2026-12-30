import { createContext, useContext } from "react";
import type { ArchitectureWorkspaceAccess } from "./use-architecture-workspace";

/** The open workspace as the header of a target's tab and the proposal card use it. */
export interface ArchitectureWorkspace extends ArchitectureWorkspaceAccess {
  rootDir: string;
  readBytes: (path: string) => Promise<Uint8Array>;
  openFile: (path: string) => void;
  /** Writes an edit a tab still holds. */
  flushPending: () => Promise<void>;
  /** Deletes a target once the user confirms it. */
  discard: (path: string) => Promise<void>;
  /** Why nothing may be written now; null when it may. */
  discardBlocked: string | null;
}

export const ArchitectureWorkspaceContext = createContext<ArchitectureWorkspace | null>(null);

export const useArchitectureWorkspace = () => useContext(ArchitectureWorkspaceContext);

/** A workspace path as a user reads it. */
export const relativeTo = (rootDir: string, path: string) => path.slice(rootDir.replace(/\/+$/, "").length + 1);
