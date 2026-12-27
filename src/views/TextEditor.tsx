import { useState } from "react";
import { ask } from "../lib/store";
import { Button, Modal } from "../ui/kit";

export type OpenFile = { path: string; text: string; modified: number | null };
type Props = {
  file: OpenFile;
  onSave: (text: string, modified: number | null) => Promise<number | null | undefined>;
  onClose: () => void;
};
export function TextEditor({ file, onSave, onClose }: Props) {
  const [text, setText] = useState(file.text);
  const [saved, setSaved] = useState({ text: file.text, modified: file.modified });
  const dirty = text !== saved.text;
  const save = async () => {
    const modified = await onSave(text, saved.modified);
    if (modified !== undefined) setSaved({ text, modified });
  };
  const close = async () => {
    if (dirty && (await ask({ title: "Discard your changes?", confirm: "Discard", danger: true })) === null) return;
    onClose();
  };
  return (
    <Modal label={`Edit ${file.path}`} onClose={close}>
      <div className="editor" style={{ width: 860 }}>
        <div className="head">
          <h2 className="grow ellipsis mono">{file.path}</h2>
          {dirty && <span className="muted">Changed</span>}
        </div>
        <textarea
          className="textarea mono grow"
          style={{ border: 0, borderRadius: 0, resize: "none", padding: "12px 18px" }}
          aria-label="File contents"
          autoFocus
          spellCheck={false}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "s") {
              e.preventDefault();
              void save();
            }
          }}
        />
        <div className="actions">
          <span className="grow" />
          <Button onClick={close}>Close</Button>
          <Button tone="primary" disabled={!dirty} onClick={save}>
            Save
          </Button>
        </div>
      </div>
    </Modal>
  );
}
