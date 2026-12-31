import { useMemo, useState } from "react";
import clsx from "clsx";
import {
  AlertTriangle,
  Boxes,
  ClipboardList,
  Compass,
  Loader2,
  MonitorUp,
  Play,
  Plus,
  Server as ServerIcon,
  Settings as SettingsIcon,
} from "lucide-react";

import AccountAvatar from "./AccountAvatar";
import AccountsModal from "./AccountsModal";
import InstanceIcon from "./InstanceIcon";
import NewInstanceModal from "./NewInstanceModal";
import NewServerModal from "./NewServerModal";
import { OLD_ADDRESS_LABEL, linksPointAtOldAddress } from "../lib/share";
import { shortcutHint } from "../lib/shortcuts";
import { useStore } from "../lib/store";
import type { Route } from "../lib/store";

import styles from "./Sidebar.module.css";

/** The screens the Servers row leads to. */
const SERVER_VIEWS = new Set<Route["view"]>(["servers", "server", "remoteServer"]);

export default function Sidebar() {
  const route = useStore((s) => s.route);
  const navigate = useStore((s) => s.navigate);
  const instances = useStore((s) => s.instances);
  const instancesError = useStore((s) => s.instancesError);
  const servers = useStore((s) => s.servers);
  const hosts = useStore((s) => s.hosts);
  const serversError = useStore((s) => s.serversError);
  const computers = useStore((s) => s.computers);
  const openAddComputer = useStore((s) => s.openAddComputer);
  const accounts = useStore((s) => s.accounts);
  const progress = useStore((s) => s.progress);
  const shareStatus = useStore((s) => s.shareStatus);

  const [creating, setCreating] = useState(false);
  const [creatingServer, setCreatingServer] = useState(false);
  const [managingAccounts, setManagingAccounts] = useState(false);

  const active = accounts.find((a) => a.active);

  // Most-recent first, capped: the sidebar is a shortcut, the library is the
  // complete list.
  const recent = useMemo(() => instances.slice(0, 8), [instances]);

  const isActive = (r: Route) =>
    r.view === route.view &&
    (r.view !== "instance" ||
      (route.view === "instance" && r.id === route.id));

  return (
    <aside className={styles.sidebar}>
      <div className={styles.brand}>
        <svg viewBox="0 0 512 512" className={styles.mark} aria-hidden="true">
          <path
            d="M256 60 L420 154 L420 358 L256 452 L92 358 L92 154 Z"
            fill="none"
            stroke="currentColor"
            strokeWidth="34"
            strokeLinejoin="round"
            opacity="0.35"
          />
          <path d="M256 132 L322 240 L256 300 L190 240 Z" fill="currentColor" />
          <path
            d="M190 240 L256 300 L232 386 L162 306 Z"
            fill="currentColor"
            opacity="0.75"
          />
          <path
            d="M322 240 L256 300 L280 386 L350 306 Z"
            fill="currentColor"
            opacity="0.55"
          />
        </svg>
        <span className={styles.wordmark}>Geode</span>
      </div>

      <nav className={styles.nav}>
        <button
          className={clsx(styles.navItem, isActive({ view: "library" }) && styles.navActive)}
          aria-current={isActive({ view: "library" }) ? "page" : undefined}
          onClick={() => navigate({ view: "library" })}
        >
          <Boxes size={17} />
          Library
          <kbd className={styles.key}>{shortcutHint("library")}</kbd>
        </button>
        <button
          className={clsx(styles.navItem, isActive({ view: "browse" }) && styles.navActive)}
          aria-current={isActive({ view: "browse" }) ? "page" : undefined}
          onClick={() => navigate({ view: "browse" })}
        >
          <Compass size={17} />
          Browse
          <kbd className={styles.key}>{shortcutHint("browse")}</kbd>
        </button>
        <button
          className={clsx(
            styles.navItem,
            (route.view === "plans" || route.view === "plan") && styles.navActive,
          )}
          aria-current={
            route.view === "plans" || route.view === "plan" ? "page" : undefined
          }
          onClick={() => navigate({ view: "plans" })}
        >
          <ClipboardList size={17} />
          Plans
          <kbd className={styles.key}>{shortcutHint("plans")}</kbd>
        </button>
        <button
          className={clsx(
            styles.navItem,
            SERVER_VIEWS.has(route.view) && styles.navActive,
          )}
          aria-current={SERVER_VIEWS.has(route.view) ? "page" : undefined}
          onClick={() => navigate({ view: "servers" })}
        >
          <ServerIcon size={17} />
          Servers
          <kbd className={styles.key}>{shortcutHint("servers")}</kbd>
        </button>
      </nav>

      <div className={styles.sectionHead}>
        <span>Instances</span>
        <button
          className={styles.addBtn}
          onClick={() => setCreating(true)}
          title="New instance"
          aria-label="New instance"
          data-offer
        >
          <Plus size={15} />
        </button>
      </div>

      <div className={styles.sections}>
      <div className={styles.instanceList}>
        {/* "Nothing here yet" is a claim about the folder; it is only true
            when the folder was read. The screens these lists lead to draw the
            same distinction at full length. */}
        {recent.length === 0 && (
          <p className={styles.emptyHint}>
            {instancesError
              ? "Could not read your instances."
              : "Nothing here yet — create one."}
          </p>
        )}
        {recent.map((instance) => {
          const busy = progress[`launch:${instance.id}`];
          return (
            <button
              key={instance.id}
              className={clsx(
                styles.instanceItem,
                isActive({ view: "instance", id: instance.id }) && styles.navActive,
              )}
              onClick={() => navigate({ view: "instance", id: instance.id })}
              data-thing={`instance:${instance.id}`}
              title={instance.name}
            >
              <InstanceIcon instance={instance} size={22} />
              <span className={styles.instanceName}>{instance.name}</span>
              {instance.running ? (
                <Play size={12} className={styles.runningDot} fill="currentColor" />
              ) : busy ? (
                <Loader2 size={12} className="spin" />
              ) : null}
            </button>
          );
        })}
      </div>

      <div className={styles.sectionHead}>
        <span>Servers</span>
        <span className={styles.addBtns}>
          <button
            className={styles.addBtn}
            onClick={() => openAddComputer()}
            title="Add a computer whose servers you want here too"
            aria-label="Add a computer"
            data-offer
          >
            <MonitorUp size={14} />
          </button>
          <button
            className={styles.addBtn}
            onClick={() => setCreatingServer(true)}
            title="New server"
            aria-label="New server"
            data-offer
          >
            <Plus size={15} />
          </button>
        </span>
      </div>

      <div className={styles.instanceList}>
        {/* Named only once there is another to tell it from. */}
        {computers.length > 0 && <p className={styles.computer}>This computer</p>}
        {servers.length === 0 && (
          <p className={styles.emptyHint}>
            {serversError ? "Could not read your servers." : "No servers yet."}
          </p>
        )}
        {servers.slice(0, 8).map((server) => (
          <button
            key={server.id}
            className={clsx(
              styles.instanceItem,
              route.view === "server" &&
                route.id === server.id &&
                styles.navActive,
            )}
            onClick={() => navigate({ view: "server", id: server.id })}
            data-thing={`server:${server.id}`}
            title={server.name}
          >
            {/* The same icon an instance gets. It only needs a name to
                generate one, and a server is no less a thing you recognise by
                sight in a list. */}
            <InstanceIcon
              instance={{
                id: server.id,
                name: server.name,
                iconPath: server.iconPath,
              }}
              size={22}
            />
            <span className={styles.instanceName}>
              {server.name}
              {hosts.length > 0 && (
                <span className={styles.where}>
                  {hosts.find((host) => host.id === server.host)?.name ?? "This computer"}
                </span>
              )}
            </span>
            {server.running && (
              <Play
                size={12}
                className={styles.runningDot}
                fill="currentColor"
              />
            )}
            {/* Beside the running dot rather than instead of it: a server can
                be up and still be handing out an address it has moved off. */}
            {linksPointAtOldAddress(
              server.host
                ? (hosts.find((host) => host.id === server.host)?.share?.status ?? null)
                : shareStatus,
              server.lastLinkAddress,
            ) && (
              <span
                className={styles.staleLink}
                role="img"
                title={OLD_ADDRESS_LABEL}
                aria-label={OLD_ADDRESS_LABEL}
              >
                <AlertTriangle size={12} aria-hidden="true" />
              </span>
            )}
          </button>
        ))}
      </div>

      {computers.map((computer) => (
        <div key={computer.id} className={styles.instanceList}>
          <p className={styles.computer} title={computer.name}>
            {computer.name}
          </p>
          {computer.problem !== null || computer.servers === null ? (
            <p className={styles.emptyHint} title={computer.problem ?? undefined}>
              {computer.removed
                ? "This device was removed there."
                : computer.problem !== null
                  ? "Did not answer."
                  : "Looking for it…"}
            </p>
          ) : computer.servers.length === 0 ? (
            <p className={styles.emptyHint}>No servers there yet.</p>
          ) : (
            computer.servers.slice(0, 8).map((server) => (
              <button
                key={server.id}
                className={clsx(
                  styles.instanceItem,
                  route.view === "remoteServer" &&
                    route.computer === computer.id &&
                    route.id === server.id &&
                    styles.navActive,
                )}
                onClick={() =>
                  navigate({ view: "remoteServer", computer: computer.id, id: server.id })
                }
                title={server.name}
              >
                <InstanceIcon
                  instance={{ id: server.id, name: server.name, iconPath: null }}
                  size={22}
                />
                <span className={styles.instanceName}>{server.name}</span>
                {server.running && (
                  <Play size={12} className={styles.runningDot} fill="currentColor" />
                )}
              </button>
            ))
          )}
        </div>
      ))}
      </div>

      <div className={styles.footer}>
        <button className={styles.account} onClick={() => setManagingAccounts(true)}>
          <AccountAvatar account={active ?? null} size={26} />
          <span className={styles.accountText}>
            <span className={styles.accountName}>
              {active ? active.username : "No account"}
            </span>
            <span className={styles.accountKind}>
              {active
                ? active.kind === "microsoft"
                  ? "Microsoft"
                  : "Offline"
                : "Sign in to play"}
            </span>
          </span>
        </button>

        <button
          className={clsx(styles.navItem, isActive({ view: "settings" }) && styles.navActive)}
          aria-current={isActive({ view: "settings" }) ? "page" : undefined}
          onClick={() => navigate({ view: "settings" })}
        >
          <SettingsIcon size={17} />
          Settings
          <kbd className={styles.key}>{shortcutHint("settings")}</kbd>
        </button>
      </div>

      {creating && <NewInstanceModal onClose={() => setCreating(false)} />}
      {creatingServer && (
        <NewServerModal
          onClose={() => setCreatingServer(false)}
          onCreated={(server) => {
            setCreatingServer(false);
            navigate({ view: "server", id: server.id });
          }}
        />
      )}
      {managingAccounts && (
        <AccountsModal onClose={() => setManagingAccounts(false)} />
      )}
    </aside>
  );
}
