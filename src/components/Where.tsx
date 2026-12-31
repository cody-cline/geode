import clsx from "clsx";
import { Monitor, Server as ServerIcon } from "lucide-react";

import { useStore } from "../lib/store";
import type { Server } from "../lib/types";

/**
 * Which computer a server runs on. Said of every server once there is more than
 * one computer it could be, and of none before that.
 */
export default function Where({ server }: { server: Server }) {
  const hosts = useStore((s) => s.hosts);
  if (hosts.length === 0) return null;
  const host = hosts.find((h) => h.id === server.host);
  if (!host) {
    return (
      <span className="badge">
        <Monitor size={10} />
        This computer
      </span>
    );
  }
  return (
    <span
      className={clsx("badge", host.problem !== null && "badge-warn")}
      title={host.problem ?? `Runs on ${host.name}, whether or not this computer is on`}
    >
      <ServerIcon size={10} />
      {host.name}
      {host.problem !== null && " is not answering"}
    </span>
  );
}

/** Where a server that is about to be made will run. Not asked without a choice. */
export function RunsOn({
  value,
  onChange,
}: {
  value: string | null;
  onChange: (host: string | null) => void;
}) {
  const hosts = useStore((s) => s.hosts);
  if (hosts.length === 0) return null;
  return (
    <div>
      <label className="label" htmlFor="runs-on">
        Runs on
      </label>
      <select
        id="runs-on"
        className="select"
        value={value ?? ""}
        onChange={(e) => onChange(e.target.value || null)}
      >
        <option value="">This computer</option>
        {hosts.map((host) => (
          <option key={host.id} value={host.id}>
            {host.name}
          </option>
        ))}
      </select>
    </div>
  );
}
