import Modal from "./Modal";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { Instance } from "../lib/types";

/** The question before an instance goes, wherever Delete was pressed. */
export default function DeleteInstanceModal({
  instance,
  onClose,
}: {
  instance: Instance;
  onClose: () => void;
}) {
  const sync = useStore((s) => s.sync.instances[instance.id]);

  async function destroy() {
    const { refreshInstances, toast, navigate, reportError, route } = useStore.getState();
    try {
      await api.deleteInstance(instance.id);
      if (route.view === "instance" && route.id === instance.id) {
        navigate({ view: "library" });
      }
      await refreshInstances();
      toast({ kind: "success", title: `Deleted ${instance.name}` });
    } catch (e) {
      reportError("Could not delete", e);
    }
    onClose();
  }

  return (
    <Modal
      title={`Delete ${instance.name}?`}
      subtitle="This removes the instance folder, including its worlds, configs and mods. Nothing is backed up first, and it cannot be undone."
      onClose={onClose}
      // 460 is the width of the world-delete dialog this one now refers to:
      // the same question asked about more, asked at the same size.
      width={460}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-danger" onClick={() => void destroy()}>
            Delete permanently
          </button>
        </>
      }
    >
      {sync && (
        <p style={{ fontSize: 13, lineHeight: 1.6 }}>It is deleted on {sync.with} too.</p>
      )}
      {/* The worlds, said out loud, because this screen's neighbour teaches
          the opposite rule. Deleting one world on the Worlds tab zips it
          first and says so, which is a promise a person generalises: they
          learn that Geode will not let them lose a save. Deleting the whole
          instance takes no backup of anything, and the world backups that
          tab made are inside this folder too, so they go as well. "It
          cannot be undone" does not carry any of that — it is the sentence
          every delete dialog in every application says. */}
      <p style={{ fontSize: 13, color: "var(--text-dim)", lineHeight: 1.6 }}>
        Deleting a single world on the Worlds tab backs it up first. This
        does not: every world in this instance goes with the folder, and so
        do the world backups already taken on that tab, which are kept
        inside it. Copy out anything you want to keep first.
      </p>
      <p style={{ fontSize: 13, color: "var(--text-dim)", lineHeight: 1.6 }}>
        Shared downloads (Minecraft versions, libraries, assets) stay put and
        will be reused by your other instances.
      </p>
    </Modal>
  );
}
