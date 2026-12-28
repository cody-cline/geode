import Modal from "./Modal";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { Server } from "../lib/types";

import styles from "../views/ServerView.module.css";

/** The question before a server goes, wherever Delete was pressed. */
export default function DeleteServerModal({
  server,
  onClose,
}: {
  server: Server;
  onClose: () => void;
}) {
  async function destroy() {
    const { refreshServers, navigate, reportError, route } = useStore.getState();
    try {
      await api.deleteServer(server.id);
      if (route.view === "server" && route.id === server.id) {
        navigate({ view: "servers" });
      }
      await refreshServers();
    } catch (e) {
      reportError(`Could not delete ${server.name}`, e);
    }
    onClose();
  }

  return (
    <Modal
      title={`Delete ${server.name}?`}
      subtitle="This removes the whole server folder."
      onClose={onClose}
      width={460}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-danger" onClick={() => void destroy()}>
            Delete
          </button>
        </>
      }
    >
      <p className={styles.eula}>
        Its world, its configuration, its installed content and every backup
        taken of it go with it. Nothing here is recoverable afterwards.
      </p>
    </Modal>
  );
}
