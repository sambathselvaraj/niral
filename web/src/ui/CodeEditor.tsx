import { autocompletion, type CompletionContext, type CompletionSource } from "@codemirror/autocomplete";
import { MSSQL, MySQL, PostgreSQL, SQLDialect, SQLite, sql } from "@codemirror/lang-sql";
import { rustLanguage } from "@codemirror/lang-rust";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { type Diagnostic, setDiagnostics } from "@codemirror/lint";
import { Compartment, EditorState } from "@codemirror/state";
import { EditorView, placeholder as placeholderText } from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { basicSetup } from "codemirror";
import { useEffect, useRef } from "react";
import type { Dialect, Problem } from "../types";

const DIALECTS: Record<Dialect, SQLDialect> = {
  postgres: PostgreSQL,
  mysql: MySQL,
  sqlserver: MSSQL,
  sqlite: SQLite,
};

export interface Suggestion {
  label: string;
  detail?: string;
  /** What gets typed, if not the label. */
  insert?: string;
}

export type Insert = (text: string, choose?: (code: string, line: number) => number) => void;

interface Props {
  value: string;
  /** Not needed when `readOnly`. */
  onChange?: (value: string) => void;
  readOnly?: boolean;
  language: "script" | Dialect;
  label: string;
  suggestions?: Suggestion[];
  problems?: Problem[];
  placeholder?: string;
  autoFocus?: boolean;
  /**
   * Receives functions that type text and move the cursor. Text goes to the cursor, or to the
   * start of the line that `choose` returns for the code and the line of the cursor.
   */
  onReady?: (insert: Insert, goTo: (line: number, column: number) => void) => void;
}

const colors = HighlightStyle.define([
  { tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword], color: "var(--code-keyword)" },
  { tag: [tags.string, tags.special(tags.string)], color: "var(--code-string)" },
  { tag: [tags.number, tags.bool, tags.null], color: "var(--code-number)" },
  { tag: tags.comment, color: "var(--muted)", fontStyle: "italic" },
  { tag: [tags.function(tags.variableName), tags.typeName], color: "var(--code-function)" },
]);

const theme = EditorView.theme({
  "&": { height: "100%", backgroundColor: "var(--field)", color: "var(--text)" },
  ".cm-scroller": { fontFamily: "var(--mono)", fontSize: "13px" },
  ".cm-gutters": { backgroundColor: "var(--panel)", color: "var(--muted)", border: "none" },
  ".cm-activeLine, .cm-activeLineGutter": { backgroundColor: "var(--hover)" },
  ".cm-cursor": { borderLeftColor: "var(--text)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": {
    backgroundColor: "var(--selected) !important",
  },
  ".cm-tooltip": {
    backgroundColor: "var(--panel)",
    color: "var(--text)",
    border: "1px solid var(--line)",
  },
});

/** Suggests from a fixed list, matching on everything typed since the last space or bracket. */
function source(suggestions: Suggestion[]): CompletionSource {
  return (context: CompletionContext) => {
    const word = context.matchBefore(/[\w.:[\]"]+/);
    if (!word && !context.explicit) return null;
    return {
      from: word?.from ?? context.pos,
      options: suggestions.map((s) => ({
        label: s.label,
        ...(s.detail ? { detail: s.detail } : {}),
        ...(s.insert ? { apply: s.insert } : {}),
      })),
      validFor: /^[\w.:[\]"]*$/,
    };
  };
}

/** The place of a line and column, both counted from 1, as near as the text allows. */
function position(state: EditorState, line: number, column: number) {
  const found = state.doc.line(Math.min(Math.max(line, 1), state.doc.lines));
  return Math.min(found.from + Math.max(column - 1, 0), found.to);
}

function diagnostics(state: EditorState, problems: Problem[]): Diagnostic[] {
  return problems.map((p) => {
    const from = position(state, p.line, p.column);
    const end = state.doc.lineAt(from).to;
    const word = /^\w+/.exec(state.sliceDoc(from, end))?.[0].length ?? 1;
    return { from, to: Math.min(from + word, end), severity: "error", message: p.message };
  });
}

export function CodeEditor(props: Props) {
  const { value, language, label, suggestions, problems, placeholder, autoFocus, readOnly = false } = props;
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const completion = useRef(new Compartment());
  const latest = useRef(props);
  useEffect(() => {
    latest.current = props;
  });

  useEffect(() => {
    if (!host.current) return;
    const editor = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: latest.current.value,
        extensions: [
          basicSetup,
          EditorView.lineWrapping,
          theme,
          syntaxHighlighting(colors),
          // Rhai looks enough like Rust for highlighting.
          language === "script" ? rustLanguage : sql({ dialect: DIALECTS[language] }),
          completion.current.of([]),
          placeholderText(placeholder ?? ""),
          EditorState.readOnly.of(readOnly),
          EditorView.contentAttributes.of({ "aria-label": label, ...(readOnly ? { "aria-readonly": "true" } : {}) }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) latest.current.onChange?.(update.state.doc.toString());
          }),
        ],
      }),
    });
    view.current = editor;
    if (autoFocus) editor.focus();
    latest.current.onReady?.(
      (text, choose) => {
        const { state } = editor;
        if (choose) {
          const line = choose(state.doc.toString(), state.doc.lineAt(state.selection.main.head).number);
          const from = position(state, line, 1);
          const changes = state.changes({ from, insert: text });
          editor.dispatch({ changes, selection: { anchor: from + changes.newLength - state.doc.length } });
        } else editor.dispatch(state.replaceSelection(text));
        editor.dispatch({ scrollIntoView: true });
        editor.focus();
      },
      (line, column) => {
        editor.dispatch({ selection: { anchor: position(editor.state, line, column) }, scrollIntoView: true });
        editor.focus();
      },
    );
    return () => {
      editor.destroy();
      view.current = null;
    };
  }, [language, label, placeholder, autoFocus, readOnly]);

  useEffect(() => {
    const editor = view.current;
    if (editor && editor.state.doc.toString() !== value) {
      editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value } });
    }
  }, [value]);

  useEffect(() => {
    // SQL keeps its own keyword suggestions unless there is something better to offer.
    const own = suggestions?.length ? [source(suggestions)] : null;
    const extension =
      language === "script"
        ? autocompletion({ override: own ?? [] })
        : own
          ? EditorState.languageData.of(() => own.map((autocomplete) => ({ autocomplete })))
          : [];
    view.current?.dispatch({ effects: completion.current.reconfigure(extension) });
  }, [suggestions, language]);

  useEffect(() => {
    const editor = view.current;
    if (editor) editor.dispatch(setDiagnostics(editor.state, diagnostics(editor.state, problems ?? [])));
  }, [problems]);

  return <div className="code-editor" ref={host} />;
}
