"use client";

import { useEffect, useMemo, useRef } from "react";
import { basicSetup } from "codemirror";
import { Compartment, EditorState, Prec } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { tags } from "@lezer/highlight";
import { languageForFilename } from "../lib/editor-languages.js";

const EDITOR_THEME = EditorView.theme({
  "&": { height: "100%", backgroundColor: "#050706", color: "#d7f5e2", fontSize: "12.5px" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.6", overflow: "auto" },
  ".cm-content": { caretColor: "var(--green)", padding: "8px 0" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--green)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "rgba(57, 255, 136, 0.22)",
  },
  ".cm-gutters": { backgroundColor: "#050706", color: "#556b60", border: "none", paddingLeft: "4px" },
  ".cm-activeLine": { backgroundColor: "rgba(57, 255, 136, 0.05)" },
  ".cm-activeLineGutter": { backgroundColor: "rgba(57, 255, 136, 0.08)", color: "var(--green-soft)" },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 8px 0 4px" },
  ".cm-foldGutter .cm-gutterElement": { color: "var(--muted)" },
  ".cm-tooltip": { backgroundColor: "#0c1410", border: "1px solid var(--line)", color: "var(--text)" },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "rgba(57, 255, 136, 0.15)",
    color: "var(--green-soft)",
  },
  ".cm-panels": { backgroundColor: "#050706", color: "var(--text)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-searchMatch": { backgroundColor: "rgba(255, 209, 102, 0.25)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "rgba(57, 255, 136, 0.3)" },
}, { dark: true });

const HIGHLIGHT_STYLE = HighlightStyle.define([
  { tag: [tags.keyword, tags.operatorKeyword, tags.definitionKeyword, tags.controlKeyword], color: "#ff9d8a" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "#657a6e", fontStyle: "italic" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: "#ffd166" },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: "#7cc7ff" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: "#39ff88" },
  { tag: [tags.typeName, tags.className, tags.namespace], color: "#8dffbe" },
  { tag: [tags.propertyName, tags.attributeName, tags.variableName], color: "#c9e8d5" },
  { tag: [tags.tagName, tags.definition(tags.variableName)], color: "#7cc7ff" },
  { tag: [tags.operator, tags.punctuation, tags.bracket], color: "#8fa59a" },
  { tag: [tags.heading, tags.strong], color: "#39ff88", fontWeight: "700" },
  { tag: tags.emphasis, color: "#e7efe9", fontStyle: "italic" },
  { tag: [tags.link, tags.url], color: "#7cc7ff", textDecoration: "underline" },
  { tag: [tags.quote, tags.meta, tags.processingInstruction], color: "#a4b3ac" },
  { tag: tags.invalid, color: "#ff7b7b" },
]);

export default function VmCodeEditor({ value, filename, onChange, onSave, disabled = false }) {
  const containerRef = useRef(null);
  const viewRef = useRef(null);
  const callbacks = useRef({ onChange, onSave });
  const syncingRef = useRef(false);
  const languageCompartment = useMemo(() => new Compartment(), []);
  const editableCompartment = useMemo(() => new Compartment(), []);

  useEffect(() => {
    callbacks.current = { onChange, onSave };
  }, [onChange, onSave]);

  useEffect(() => {
    if (!containerRef.current) return undefined;
    const view = new EditorView({
      parent: containerRef.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          basicSetup,
          EDITOR_THEME,
          syntaxHighlighting(HIGHLIGHT_STYLE),
          EditorView.lineWrapping,
          languageCompartment.of([]),
          editableCompartment.of(EditorState.readOnly.of(Boolean(disabled))),
          Prec.highest(keymap.of([{
            key: "Mod-s",
            preventDefault: true,
            run: () => {
              callbacks.current.onSave?.();
              return true;
            },
          }])),
          EditorView.updateListener.of((update) => {
            if (update.docChanged && !syncingRef.current) {
              callbacks.current.onChange?.(update.state.doc.toString());
            }
          }),
          EditorView.contentAttributes.of({ "aria-label": filename }),
        ],
      }),
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // The parent remounts this editor when the file path changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const view = viewRef.current;
    if (!view || view.state.doc.toString() === value) return;
    syncingRef.current = true;
    try {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: value } });
    } finally {
      syncingRef.current = false;
    }
  }, [value]);

  useEffect(() => {
    viewRef.current?.dispatch({
      effects: editableCompartment.reconfigure(EditorState.readOnly.of(Boolean(disabled))),
    });
  }, [disabled, editableCompartment]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return undefined;
    const description = languageForFilename(filename);
    if (!description) {
      view.dispatch({ effects: languageCompartment.reconfigure([]) });
      return undefined;
    }
    let cancelled = false;
    description.load().then((support) => {
      if (!cancelled && viewRef.current === view) {
        view.dispatch({ effects: languageCompartment.reconfigure(support) });
      }
    }).catch(() => {
      if (!cancelled && viewRef.current === view) {
        view.dispatch({ effects: languageCompartment.reconfigure([]) });
      }
    });
    return () => { cancelled = true; };
  }, [filename, languageCompartment]);

  return <div ref={containerRef} className="vm-code-editor" />;
}
