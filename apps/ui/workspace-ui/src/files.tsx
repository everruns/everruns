"use client";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { MarkdownRenderer } from "./markdown";

export type Translate = (source: string, values?: Record<string, string | number>) => string;
export type WorkspaceFile = { path: string; is_directory: boolean; size_bytes?: number };
export interface WorkspaceFileSource {
  /** Change this key when the resource or audience changes; the workspace resets its state. */
  key: string;
  list(path: string): Promise<WorkspaceFile[]>;
  read(path: string): Promise<{ content: string }>;
  writes?: {
    save(path: string, content: string, create: boolean): Promise<unknown>;
    remove(path: string): Promise<unknown>;
  };
}
export function FileWorkspace(props: {
  source: WorkspaceFileSource;
  t: Translate;
  confirmDelete: (path: string) => boolean | Promise<boolean>;
}) {
  return <FileWorkspaceSession key={props.source.key} {...props} />;
}
function FileWorkspaceSession({
  source,
  t,
  confirmDelete,
}: {
  source: WorkspaceFileSource;
  t: Translate;
  confirmDelete: (path: string) => boolean | Promise<boolean>;
}) {
  const [directory, setDirectory] = useState("/");
  const [files, setFiles] = useState<WorkspaceFile[]>([]);
  const [selected, setSelected] = useState<string>();
  const [content, setContent] = useState("");
  const [newName, setNewName] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [revision, setRevision] = useState(0);
  const [editingNew, setEditingNew] = useState(false);
  const requestId = useRef(0);
  const currentSource = useRef(source);
  useEffect(() => {
    currentSource.current = source;
  }, [source]);
  useEffect(() => {
    let active = true;
    setLoading(true);
    currentSource.current
      .list(directory)
      .then((items) => {
        if (active) setFiles(items);
      })
      .catch((reason: Error) => active && setError(reason.message))
      .finally(() => active && setLoading(false));
    return () => {
      active = false;
    };
  }, [directory, revision]);
  useEffect(
    () => () => {
      requestId.current++;
    },
    [],
  );
  async function open(file: WorkspaceFile) {
    const id = ++requestId.current;
    setError("");
    setSelected(undefined);
    if (file.is_directory) {
      setDirectory(file.path);
      return;
    }
    setLoading(true);
    try {
      const data = await source.read(file.path);
      if (id !== requestId.current) return;
      setContent(data.content);
      setSelected(file.path);
      setEditingNew(false);
    } catch (reason) {
      if (id === requestId.current) setError((reason as Error).message);
    } finally {
      if (id === requestId.current) setLoading(false);
    }
  }
  return (
    <div className="er-file-workspace">
      <aside className="er-file-list">
        <div className="er-file-path">
          <button
            type="button"
            disabled={directory === "/" || busy}
            aria-label={t("Parent folder")}
            onClick={() => {
              requestId.current++;
              setSelected(undefined);
              setDirectory(directory.slice(0, directory.lastIndexOf("/")) || "/");
            }}
          >
            ↑
          </button>
          <code>{directory}</code>
        </div>
        <nav aria-label={t("Files")}>
          {files.map((file) => (
            <button
              type="button"
              disabled={busy}
              key={file.path}
              aria-current={selected === file.path ? "page" : undefined}
              onClick={() => void open(file)}
            >
              <span aria-hidden>{file.is_directory ? "▸" : "▤"}</span> {file.path.split("/").pop()}
            </button>
          ))}
        </nav>
        {!loading && files.length === 0 && <p>{t("No files in this folder.")}</p>}
        {source.writes && (
          <form
            onSubmit={async (event) => {
              event.preventDefault();
              if (busy || !newName.trim()) return;
              const path = `${directory.replace(/\/$/, "")}/${newName}`;
              setBusy(true);
              setError("");
              requestId.current++;
              try {
                await source.writes!.save(path, "", true);
                setContent("");
                setSelected(path);
                setEditingNew(true);
                setNewName("");
                setRevision((v) => v + 1);
              } catch (reason) {
                setError((reason as Error).message);
              } finally {
                setBusy(false);
              }
            }}
          >
            <label>
              {t("New file")}
              <input
                value={newName}
                onChange={(event) => setNewName(event.target.value)}
                maxLength={200}
                placeholder="notes.md"
              />
            </label>
            <button disabled={busy || !newName.trim()}>{t("Create file")}</button>
          </form>
        )}
      </aside>
      <div className="er-file-panel">
        {error && <p role="alert">{t(error)}</p>}
        {selected ? (
          <FileDocument
            key={selected}
            path={selected}
            content={content}
            t={t}
            initialEditing={editingNew}
            onSave={
              source.writes
                ? async (value) => {
                    await source.writes!.save(selected, value, false);
                    setContent(value);
                    setRevision((v) => v + 1);
                  }
                : undefined
            }
            onBusyChange={setBusy}
            actions={
              source.writes && (
                <button
                  disabled={busy}
                  type="button"
                  onClick={async () => {
                    if (!(await confirmDelete(selected))) return;
                    setBusy(true);
                    setError("");
                    try {
                      await source.writes!.remove(selected);
                      setSelected(undefined);
                      setRevision((v) => v + 1);
                    } catch (reason) {
                      setError((reason as Error).message);
                    } finally {
                      setBusy(false);
                    }
                  }}
                >
                  {t("Delete file")}
                </button>
              )
            }
          />
        ) : (
          <p role={loading ? "status" : undefined} className="er-file-empty">
            {loading ? t("Loading…") : t("Select a file to read.")}
          </p>
        )}
      </div>
    </div>
  );
}
export function FileDocument({
  path,
  content,
  t,
  onSave,
  actions,
  initialEditing = false,
  onBusyChange,
}: {
  path: string;
  content: string;
  t: Translate;
  onSave?: (content: string) => Promise<unknown>;
  actions?: ReactNode;
  initialEditing?: boolean;
  onBusyChange?: (busy: boolean) => void;
}) {
  const [view, setView] = useState<"preview" | "source" | "edit">(
    initialEditing && onSave ? "edit" : "preview",
  );
  const [draft, setDraft] = useState(content);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const editing = view === "edit" && !!onSave;
  return (
    <section className="er-file-document" aria-label={path.split("/").pop()}>
      <div className="er-file-toolbar">
        <strong>{path.split("/").pop()}</strong>
        <div>
          <button
            disabled={saving}
            aria-pressed={view === "preview"}
            onClick={() => setView("preview")}
          >
            {t("Preview")}
          </button>
          <button
            disabled={saving}
            aria-pressed={view === "source"}
            onClick={() => setView("source")}
          >
            {t("Source")}
          </button>
          {onSave && (
            <button
              disabled={saving}
              aria-pressed={editing}
              onClick={() => {
                if (view !== "edit") setDraft(content);
                setView("edit");
                setSaved(false);
              }}
            >
              {t("Edit")}
            </button>
          )}
        </div>
      </div>
      {error && <p role="alert">{t(error)}</p>}
      {view === "preview" ? (
        <article className="er-file-preview">
          {/\.md$/i.test(path) ? (
            <MarkdownRenderer>{content}</MarkdownRenderer>
          ) : (
            <pre>{content}</pre>
          )}
        </article>
      ) : (
        <textarea
          className="er-file-source"
          aria-label={t("File content")}
          readOnly={!editing}
          disabled={saving}
          value={editing ? draft : content}
          onChange={(event) => setDraft(event.target.value)}
          spellCheck={false}
        />
      )}
      {editing && (
        <div className="er-file-actions">
          <button
            disabled={saving}
            onClick={async () => {
              if (!onSave || saving) return;
              setSaving(true);
              onBusyChange?.(true);
              setError("");
              try {
                await onSave(draft);
                setView("preview");
                setSaved(true);
              } catch (reason) {
                setError((reason as Error).message);
              } finally {
                setSaving(false);
                onBusyChange?.(false);
              }
            }}
          >
            {t("Save changes")}
          </button>
          <button
            disabled={saving}
            onClick={() => {
              setDraft(content);
              setError("");
              setView("preview");
            }}
          >
            {t("Cancel")}
          </button>
          {actions}
        </div>
      )}
      {saved && <p role="status">{t("Saved")}</p>}
    </section>
  );
}
