"use client";

import { useCallback, useEffect, useRef, useState } from "react";

const RESET_PHRASE = "RESET CHECKPOINT";

export function useVmDialog(t) {
  const [request, setRequest] = useState(null);
  const pending = useRef(null);
  const ask = useCallback((options) => new Promise((resolve) => {
    if (pending.current) return resolve(null);
    pending.current = resolve;
    setRequest(options);
  }), []);

  useEffect(() => () => {
    pending.current?.(null);
    pending.current = null;
  }, []);

  function finish(value) {
    pending.current?.(value);
    pending.current = null;
    setRequest(null);
  }

  return {
    ask,
    dialog: request && <VmDialog key={request.kind} {...request} t={t} finish={finish} />,
  };
}

function VmDialog({ kind, message, t, finish }) {
  const dialog = useRef(null);
  const input = useRef(null);
  const reset = kind === "reset";
  const create = kind === "file" || kind === "directory";
  const [value, setValue] = useState(kind === "file" ? "file.txt" : kind === "directory" ? "folder" : "");
  const valid = reset ? value === RESET_PHRASE : !create || Boolean(value.trim());
  const action = {
    reset: t("demo.reset"),
    file: t("demo.filesNewFile"),
    directory: t("demo.filesNewFolder"),
    discard: t("demo.dialogDiscard"),
    overwrite: t("demo.dialogOverwrite"),
    web: t("demo.dialogConfirm"),
  }[kind];

  useEffect(() => {
    const node = dialog.current;
    node.showModal();
    input.current?.select();
    return () => node.close();
  }, []);

  function close(result) {
    dialog.current.close();
    finish(result);
  }

  return (
    <dialog ref={dialog} className="vm-dialog" data-kind={kind} aria-labelledby="vm-dialog-title"
      aria-describedby="vm-dialog-message" onCancel={(event) => { event.preventDefault(); close(null); }}
      onKeyDown={(event) => event.stopPropagation()}>
      <form onSubmit={(event) => {
        event.preventDefault();
        if (valid) close(create ? value : true);
      }}>
        <div className="vm-dialog-id" aria-hidden="true">
          <svg viewBox="0 0 24 24">
            <path d={reset ? "M12 3 2 21h20ZM12 10v4m0 3v.3" : "m4 6 6 6-6 6m9 0h7"} />
          </svg>
          nxa / {kind === "web" ? "Web" : "WebVM"}
        </div>
        <h3 id="vm-dialog-title">{action}</h3>
        <p id="vm-dialog-message">{message}</p>
        {(create || reset) && (
          <label>
            {reset && <span>{t("demo.resetType")} <code>{RESET_PHRASE}</code></span>}
            <input ref={input} value={value} onChange={(event) => setValue(event.target.value)}
              aria-labelledby={create ? "vm-dialog-message" : undefined}
              autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} />
          </label>
        )}
        <div className="vm-dialog-actions">
          <button type="button" onClick={() => close(null)}>{t("demo.dialogCancel")}</button>
          <button type="submit" disabled={!valid}>{action}</button>
        </div>
      </form>
    </dialog>
  );
}
