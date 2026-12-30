import Editor, { type OnMount } from "@monaco-editor/react";
import { useCallback, useEffect, useRef } from "react";
import { useMonacoTheme } from "../../theme/color-mode";
import { useOwnedEditorText } from "../use-owned-editor-text";

export interface SourceEditorProps {
  filePath: string;
  text: string;
  onChange: (next: string) => void;
  readOnly: boolean;
  /** A place to show, again whenever `nonce` moves. */
  reveal: { line: number; column: number; nonce: number } | null;
}

/** The text editor of an architecture file: plain YAML, no Telo language
 *  features, since the file is no manifest. */
export function ArchitectureSourceEditor({ text, onChange, readOnly, reveal }: SourceEditorProps) {
  const theme = useMonacoTheme();
  const owned = useOwnedEditorText(text, onChange);
  const editorRef = useRef<Parameters<OnMount>[0] | null>(null);
  const shownRef = useRef(0);

  const show = useCallback(() => {
    const editor = editorRef.current;
    if (!editor || !reveal || reveal.nonce === shownRef.current) return;
    shownRef.current = reveal.nonce;
    const position = { lineNumber: reveal.line, column: reveal.column };
    editor.revealPositionInCenter(position);
    editor.setPosition(position);
    editor.focus();
  }, [reveal]);
  useEffect(show, [show]);

  return (
    <Editor
      height="100%"
      theme={theme}
      language="yaml"
      defaultValue={text}
      onChange={owned.onChange}
      onMount={(editor) => {
        editorRef.current = editor;
        owned.attach(editor);
        show();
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
        ariaLabel: "Architecture source",
        fixedOverflowWidgets: true,
      }}
    />
  );
}
