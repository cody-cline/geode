import { useEffect, useState } from "react";

import Modal from "./Modal";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import { AddComputerForm } from "../manage/AddComputer";
import type { Computer } from "../manage/types";

/** Pairing this computer with another one, whose servers then show up here. */
export default function AddComputerModal({
  link,
  onAdded,
  onClose,
}: {
  link?: string;
  onAdded: (computer: Computer) => void;
  onClose: () => void;
}) {
  const navigate = useStore((s) => s.navigate);
  const [name, setName] = useState("");

  useEffect(() => {
    api.deviceName().then(setName, () => {});
  }, []);

  return (
    <Modal title="Add a computer" onClose={onClose} width={460}>
      <AddComputerForm link={link} suggestedName={name} onAdded={onAdded} />
      {/* The other kind of machine, for whoever looks for it here. */}
      <p className="hint">
        Is it a host, which runs Geode with no window?{" "}
        <button
          className="btn btn-sm"
          onClick={() => {
            onClose();
            navigate({ view: "settings", tab: "hosts" });
          }}
        >
          Add a host
        </button>
      </p>
    </Modal>
  );
}
