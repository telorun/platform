import { useCallback, useEffect, useRef, useState } from "react";
import type { WorkspaceChanges } from "../loader/observed-workspace-adapter";

const DEBOUNCE_MS = 500;
const OVERTAKEN =
  "This file was changed while your edit could not be saved. Copy your edit, then open the file again.";

export interface FileBuffer {
  /** The text as edited, saved or not; null until read. */
  text: string | null;
  error: string | null;
  change: (next: string) => void;
  /** Writes an edit the autosave still holds, and resolves once every write of
   *  this buffer has landed; rejects where the last one failed. */
  flush: () => Promise<void>;
}

/** A workspace file held for editing: read once, autosaved on a debounce, the
 *  pending edit written on unmount. With `changes`, a write by anyone else is
 *  read again, unless an edit here is waiting to be written — one whose save was
 *  refused included, which the next `flush` writes again. A waiting edit that
 *  such a write overtakes is never written: the text stays, `flush` rejects and
 *  unmounting drops it, until the user edits on. Mount one per file. */
export function useFileBuffer(
  filePath: string,
  readFile: (path: string) => Promise<string>,
  saveFile: (path: string, text: string) => Promise<void>,
  options: { skip?: boolean; changes?: WorkspaceChanges } = {},
): FileBuffer {
  const { skip = false, changes } = options;
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Latest unsaved text, mirrored for the flush-on-unmount path (state is stale
  // inside the cleanup closure).
  const pendingRef = useRef<string | null>(null);
  const writtenRef = useRef<Promise<void>>(Promise.resolve());
  const writesRef = useRef(0);
  const editsRef = useRef(0);
  const savingRef = useRef(0);
  const changesRef = useRef(0);
  // Someone else changed the file under the pending edit.
  const overtakenRef = useRef(false);
  // The file's text as last shown or written here, which a pending edit was made on.
  const storedRef = useRef<string | null>(null);
  const writeRef = useRef<() => Promise<void>>(() => Promise.resolve());

  useEffect(() => {
    if (skip) return;
    let cancelled = false;
    let reads = 0;
    setText(null);
    setError(null);
    const read = () => {
      const order = ++reads;
      const edits = editsRef.current;
      // Behind this buffer's own writes, so a read never brings an older text back.
      writtenRef.current
        .catch(() => undefined)
        .then(() => readFile(filePath))
        .then((content) => {
          if (cancelled || order !== reads) return;
          // The change was elsewhere in the workspace: the edit is still good to save.
          if (overtakenRef.current && content === storedRef.current) {
            overtakenRef.current = false;
            setError(null);
            // The write itself holds its failure as `error`.
            writeRef.current().catch(() => undefined);
            return;
          }
          if (edits !== editsRef.current || pendingRef.current !== null) return;
          storedRef.current = content;
          setText(content);
          setError(null);
        })
        .catch((err) => {
          // An overtaken edit stays on screen, even where the file is gone.
          if (cancelled || order !== reads || overtakenRef.current) return;
          setText(null);
          setError(err instanceof Error ? err.message : String(err));
        });
    };
    read();
    const unsubscribe = changes?.subscribe((change) => {
      const touched =
        change.kind === "workspace" ||
        // A path above the file is a directory that was renamed or deleted.
        change.paths.some((path) => path === filePath || filePath.startsWith(`${path}/`));
      if (!touched) return;
      changesRef.current += 1;
      // While this buffer is saving, the change announced is its own.
      if (pendingRef.current !== null && savingRef.current === 0) {
        overtakenRef.current = true;
        setError(OVERTAKEN);
      }
      read();
    });
    return () => {
      cancelled = true;
      unsubscribe?.();
    };
  }, [filePath, skip, readFile, changes]);

  const write = useCallback(() => {
    if (debounceRef.current) clearTimeout(debounceRef.current);
    debounceRef.current = null;
    if (overtakenRef.current) return Promise.reject(new Error(OVERTAKEN));
    const pending = pendingRef.current;
    pendingRef.current = null;
    if (pending !== null) {
      const order = ++writesRef.current;
      writtenRef.current = writtenRef.current
        .catch(() => undefined)
        .then(async () => {
          const changesBefore = changesRef.current;
          savingRef.current += 1;
          try {
            await saveFile(filePath, pending);
            storedRef.current = pending;
            setError(null);
          } catch (err) {
            // Still unsaved, unless a newer edit or write has taken its place.
            if (order === writesRef.current) pendingRef.current ??= pending;
            // A refused save changes nothing, so a change during it was someone else's.
            if (pendingRef.current !== null && changesRef.current !== changesBefore) {
              overtakenRef.current = true;
              setError(OVERTAKEN);
              throw new Error(OVERTAKEN, { cause: err });
            }
            setError(err instanceof Error ? err.message : String(err));
            throw err;
          } finally {
            savingRef.current -= 1;
          }
        });
    }
    return writtenRef.current;
  }, [filePath, saveFile]);
  useEffect(() => {
    writeRef.current = write;
  }, [write]);

  // Flush a pending edit when the owner unmounts (tab switch / close) so a
  // sub-debounce buffer isn't lost.
  useEffect(
    () => () => {
      // An overtaken edit is dropped, as the error it showed said it would be.
      if (pendingRef.current === null || overtakenRef.current) return;
      // Unmounting, so there is no UI to show this in — log instead of
      // swallowing, so a failed final save is visible.
      write().catch((err) => console.error(`Failed to save ${filePath} on close:`, err));
    },
    [filePath, write],
  );

  const change = useCallback(
    (next: string) => {
      editsRef.current += 1;
      // The user edits on, knowing the file changed.
      overtakenRef.current = false;
      setText(next);
      pendingRef.current = next;
      if (debounceRef.current) clearTimeout(debounceRef.current);
      debounceRef.current = setTimeout(() => {
        // The write itself holds its failure as `error`.
        write().catch(() => undefined);
      }, DEBOUNCE_MS);
    },
    [write],
  );

  return { text, error, change, flush: write };
}
