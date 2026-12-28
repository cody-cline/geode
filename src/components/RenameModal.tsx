import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";

import Modal from "./Modal";
import { api } from "../lib/api";
import { useStore } from "../lib/store";

/** A new name for an instance or a server, asked for from its right-click menu. */
export default function RenameModal({
  view,
  thing,
  onClose,
}: {
  view: "instance" | "server";
  thing: { id: string; name: string };
  onClose: () => void;
}) {
  const refreshInstances = useStore((s) => s.refreshInstances);
  const refreshServers = useStore((s) => s.refreshServers);
  const reportError = useStore((s) => s.reportError);
  const [name, setName] = useState(thing.name);
  const [saving, setSaving] = useState(false);
  // After the dialog has taken the keyboard for itself, which an `autoFocus`
  // comes too early for.
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => field.current?.select(), []);

  async function save() {
    setSaving(true);
    try {
      if (view === "instance") {
        await api.updateInstance(thing.id, { name });
        await refreshInstances();
      } else {
        await api.updateServer(thing.id, { name });
        await refreshServers();
      }
      onClose();
    } catch (e) {
      reportError(`Could not rename ${thing.name}`, e);
      setSaving(false);
    }
  }

  return (
    <Modal
      title={`Rename ${thing.name}`}
      onClose={onClose}
      width={420}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            className="btn btn-primary"
            onClick={() => void save()}
            disabled={!name.trim() || saving}
          >
            {saving && <Loader2 size={14} className="spin" />}
            Rename
          </button>
        </>
      }
    >
      <label className="label" htmlFor="new-name-for-it">
        Name
      </label>
      <input
        ref={field}
        id="new-name-for-it"
        className="input"
        value={name}
        onChange={(e) => setName(e.target.value)}
      />
    </Modal>
  );
}
