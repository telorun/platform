import Editor from "@monaco-editor/react";
import { FileWarning } from "lucide-react";
import { isBinaryFile, languageForFile } from "../../file-types";
import { useFileBuffer } from "../../hooks/useFileBuffer";
import { pathBasename } from "../../loader/paths";
import { useMonacoTheme } from "../../theme/color-mode";

interface FileEditorProps {
  filePath: string;
  readFile: (path: string) => Promise<string>;
  saveFile: (path: string, text: string) => Promise<void>;
  /** True while the authoring agent holds the workspace — the buffer renders
   *  read-only (saves are also rejected upstream, but typing must be blocked
   *  visibly, not swallowed at save time). */
  readOnly?: boolean;
}

/** Raw-text editor for a non-telo workspace file. Loads content via the
 *  workspace adapter, edits in Monaco, and autosaves on a debounce. Binary
 *  files render a placeholder instead of feeding garbage into the editor.
 *  Keyed by `filePath` at the call site, so switching tabs remounts with the
 *  next file's content; an unsaved buffer is flushed on unmount. */
export function FileEditor({ filePath, readFile, saveFile, readOnly = false }: FileEditorProps) {
  const binary = isBinaryFile(filePath);
  const monacoTheme = useMonacoTheme();
  const { text, error, change } = useFileBuffer(filePath, readFile, saveFile, { skip: binary });

  if (binary) {
    return (
      <Surface>
        <div className="flex flex-1 flex-col items-center justify-center gap-2 text-zinc-400 dark:text-zinc-600">
          <FileWarning className="size-8" />
          <p className="text-sm">Can't preview this file type</p>
          <p className="text-xs">{pathBasename(filePath)}</p>
        </div>
      </Surface>
    );
  }

  if (error) {
    return (
      <Surface>
        <div className="flex flex-1 items-center justify-center px-6 text-center text-sm text-red-500 dark:text-red-400">
          {error}
        </div>
      </Surface>
    );
  }

  if (text === null) {
    return (
      <Surface>
        <div className="flex flex-1 items-center justify-center text-sm text-zinc-400 dark:text-zinc-600">
          Loading…
        </div>
      </Surface>
    );
  }

  return (
    <Surface>
      <div className="min-h-0 flex-1">
        <Editor
          height="100%"
          theme={monacoTheme}
          language={languageForFile(filePath)}
          defaultValue={text}
          onChange={(value) => {
            if (value !== undefined) change(value);
          }}
          options={{
            minimap: { enabled: false },
            fontSize: 12,
            wordWrap: "on",
            scrollBeyondLastLine: false,
            automaticLayout: true,
            tabSize: 2,
            readOnly,
            readOnlyMessage: { value: "Editing is paused while the agent is working." },
            fixedOverflowWidgets: true,
          }}
        />
      </div>
    </Surface>
  );
}

function Surface({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex h-full flex-1 flex-col overflow-hidden bg-white dark:bg-zinc-950">
      {children}
    </div>
  );
}
