import { useEffect, useState } from "react";
import { Copy, Loader2, PackageOpen, Route, Trash2 } from "lucide-react";

import ExportModal from "../../components/ExportModal";
import ImageField from "../../components/ImageField";
import GameSandboxSetting from "../../components/GameSandboxSetting";
import Log4ShellSetting from "../../components/Log4ShellSetting";
import Modal from "../../components/Modal";
import ReplanModal from "../../components/ReplanModal";
import StatusNote from "../../components/StatusNote";
import { api, errorMessage } from "../../lib/api";
import {
  forbiddenPlayerHint,
  lastSyncLine,
  serverSettingsHint,
  yourSetting,
} from "../../lib/share";
import { hasLog4Shell } from "../../lib/mcversion";
import { useStore } from "../../lib/store";
import { LOADERS } from "../../lib/types";
import type {
  Instance,
  InstanceOverrides,
  LastServerSync,
  RetargetReport,
  YourSetting,
} from "../../lib/types";

import viewStyles from "../ServerView.module.css";
import styles from "./SettingsTab.module.css";

/** Empty inputs mean "inherit the global default", not "set to zero". */
function numberOrNull(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;
  const n = Number(trimmed);
  return Number.isFinite(n) ? n : null;
}

/** For when a field is left. While somebody types, it eats every space. */
function textOrNull(value: string): string | null {
  const trimmed = value.trim();
  return trimmed === "" ? null : trimmed;
}

/**
 * Which heading on this form each override is written under.
 *
 * So the save bar can name what it would write, in the words somebody just
 * scrolled past, rather than saying only "You have unsaved changes" — which
 * is the one thing the bar being there already tells them. Keyed by every
 * override there is, so a new one has to be filed under a heading here before
 * this compiles, and listed in the order the sections appear below, because a
 * `Set` keeps what it was given first.
 */
const OVERRIDE_SECTION: Record<keyof InstanceOverrides, string> = {
  memoryMb: "Java & performance",
  javaArgs: "Java & performance",
  javaPath: "Java & performance",
  allowLog4shell: "Java & performance",
  allowUnsandboxed: "Java & performance",
  allowMicrophone: "Java & performance",
  width: "Window",
  height: "Window",
  fullscreen: "Window",
  quickPlayServer: "Window",
  env: "Environment",
  wrapperCommand: "Environment",
  preLaunchCommand: "Hooks",
  postExitCommand: "Hooks",
};

/** The environment as a textarea shows it: one `NAME=value` per line. */
function envToText(env: Record<string, string> | undefined): string {
  return Object.entries(env ?? {})
    .map(([name, value]) => `${name}=${value}`)
    .join("\n");
}

/**
 * And back again. Split on the first `=` only, since a value may hold more of
 * them — `SDL_LOGGING=video=verbose` is a real one. A line without an `=` is
 * not a variable yet and is left out rather than stored under an empty name.
 */
function envFromText(text: string): Record<string, string> {
  const env: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const at = line.indexOf("=");
    if (at <= 0) continue;
    const name = line.slice(0, at).trim();
    if (name !== "") env[name] = line.slice(at + 1);
  }
  return env;
}

export default function SettingsTab({ instance }: { instance: Instance }) {
  const config = useStore((s) => s.config);
  const navigate = useStore((s) => s.navigate);
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);
  const refreshInstances = useStore((s) => s.refreshInstances);

  const [name, setName] = useState(instance.name);
  const [group, setGroup] = useState(instance.group ?? "");
  const [notes, setNotes] = useState(instance.notes);
  const [overrides, setOverrides] = useState<InstanceOverrides>(instance.overrides);
  // The environment is edited as text and stored as a map, so the textarea
  // keeps its own copy: deriving it back from the map every keystroke would
  // delete a line the moment it was half-typed, before it had an `=` in it.
  const [envText, setEnvText] = useState(() => envToText(instance.overrides.env));

  const [loaderVersions, setLoaderVersions] = useState<string[]>([]);
  /**
   * Why the loader's builds could not be read, when they could not.
   *
   * An empty list takes the select's one-option fallback, which holds
   * whatever build the instance is on — indistinguishable from a loader that
   * really publishes one build. Somebody trying to move off a broken build
   * then has nothing to move to and nothing saying why.
   */
  const [versionsFailed, setVersionsFailed] = useState<string | null>(null);
  /** Bumped by the Try again beside that select, for the same reason. */
  const [askVersions, setAskVersions] = useState(0);
  const [loader, setLoader] = useState(instance.loader);
  const [loaderVersion, setLoaderVersion] = useState(instance.loaderVersion);

  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [duplicating, setDuplicating] = useState(false);
  const [changingServerSide, setChangingServerSide] = useState(false);
  const [changingSettings, setChangingSettings] = useState(false);
  /** The "where else could this run?" dialog, open or not. */
  const [asking, setAsking] = useState(false);
  const [systemMemory, setSystemMemory] = useState<number | null>(null);
  /**
   * What the last update from this instance's server changed in its settings
   * files. `undefined` while it is being read, `null` when no update has
   * changed one.
   */
  const [sync, setSync] = useState<LastServerSync | null | undefined>(undefined);
  /**
   * Why the last update could not be read, when it could not.
   *
   * The two values above are the only two answers `null` can stand for, and
   * the catch used to write it for a third: a read that failed was recorded
   * as "the server has changed nothing". That hides the whole panel, and with
   * it every "Change it back" button — which is the only route in the app to
   * undo a setting a server pushed.
   */
  const [syncFailed, setSyncFailed] = useState<string | null>(null);
  /**
   * Bumped by the Try again this panel carries. The read belongs to the
   * instance the tab is open on and the effect owns the guard that keeps a
   * stale answer out, so asking again is a change to what it depends on.
   */
  const [askSync, setAskSync] = useState(0);
  /** The setting being put back, by its file and key, so only its own row waits. */
  const [reverting, setReverting] = useState<string | null>(null);

  useEffect(() => {
    api.systemMemoryMb().then(setSystemMemory).catch(() => setSystemMemory(null));
  }, []);

  // Read for a joined instance only: nothing else has a server to have
  // changed anything.
  useEffect(() => {
    if (!instance.joined) {
      setSync(null);
      setSyncFailed(null);
      return;
    }
    let cancelled = false;
    api
      .lastServerSync(instance.id)
      .then((found) => {
        if (cancelled) return;
        setSync(found);
        setSyncFailed(null);
      })
      .catch((e) => {
        if (cancelled) return;
        // `null` as well, because the skeleton this screen has for `undefined`
        // is a claim of its own and the read is over. What the panel renders
        // is decided by the failure below, which is checked first.
        setSync(null);
        setSyncFailed(errorMessage(e));
      });
    return () => {
      cancelled = true;
    };
  }, [instance.id, instance.joined, askSync]);

  useEffect(() => {
    if (loader === "vanilla") {
      setLoaderVersions([]);
      setVersionsFailed(null);
      return;
    }
    let cancelled = false;
    api
      .listLoaderVersions(loader, instance.mcVersion)
      .then((list) => {
        if (cancelled) return;
        setLoaderVersions(list);
        setVersionsFailed(null);
        // Switching loader family invalidates the old version string.
        if (!list.includes(loaderVersion)) setLoaderVersion(list[0] ?? "");
      })
      .catch((e) => {
        if (cancelled) return;
        // The list goes empty, which leaves the select holding the one build
        // this instance already has — and `loaderVersion` is deliberately not
        // touched here, because the fallback is the honest answer to a read
        // that did not happen. What is not honest is leaving it looking like
        // a loader that publishes exactly one build, which is what the line
        // beside the select is for.
        setLoaderVersions([]);
        setVersionsFailed(errorMessage(e));
      });
    return () => {
      cancelled = true;
    };
    // `loaderVersion` is intentionally not a dependency: it is what we set.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loader, instance.mcVersion, askVersions]);

  // What Save would write, named rather than counted: the loader is on this
  // same form, and it is the one field here that decides what the next launch
  // downloads rather than only what this screen says.
  const loaderChanged = loader !== instance.loader;
  const changed: string[] = [];
  if (name !== instance.name) changed.push("the name");
  if (group !== (instance.group ?? "")) changed.push("the group");
  if (notes !== instance.notes) changed.push("the notes");
  if (loaderChanged) changed.push("the mod loader");
  else if (loaderVersion !== instance.loaderVersion) changed.push("the loader version");
  const sections = new Set<string>();
  for (const key of Object.keys(OVERRIDE_SECTION) as (keyof InstanceOverrides)[]) {
    if (JSON.stringify(overrides[key]) !== JSON.stringify(instance.overrides[key])) {
      sections.add(OVERRIDE_SECTION[key]);
    }
  }
  changed.push(...sections);
  const dirty = changed.length > 0;

  async function save() {
    setSaving(true);
    try {
      await api.updateInstance(instance.id, {
        name,
        group: textOrNull(group),
        notes,
        loader,
        loaderVersion,
        overrides,
      });
      await refreshInstances();
      toast({ kind: "success", title: "Saved" });
    } catch (e) {
      reportError("Could not save", e);
    } finally {
      setSaving(false);
    }
  }

  // Applied the moment it is ticked rather than with Save: it renames files on
  // disk, and a box that says off while the mods are still on would be a lie.
  async function setServerSideMods(on: boolean) {
    setChangingServerSide(true);
    try {
      const changed = await api.setServerSideMods(instance.id, on);
      await refreshInstances();
      toast({
        kind: "success",
        title: on ? "Server-side mods on" : "Server-side mods off",
        body:
          changed > 0
            ? `Turned ${on ? "on" : "off"} ${changed} mod${changed === 1 ? "" : "s"}.`
            : undefined,
      });
    } catch (e) {
      reportError("Could not change server-side mods", e);
    } finally {
      setChangingServerSide(false);
    }
  }

  /**
   * Let this server's settings changes reach this instance, or stop them.
   *
   * Applied the moment it is ticked, like the switch above it, and nothing on
   * disk changes either way — it decides what the next update writes.
   */
  async function setServerSettings(on: boolean) {
    setChangingSettings(true);
    try {
      await api.setServerSettingsAllowed(instance.id, on);
      await refreshInstances();
      toast({
        kind: "success",
        title: on ? "The server can update settings" : "The server's settings are off",
        body: on
          ? "Everything it changed while this was off arrives the next time you press Play."
          : "Nothing here changed. Your settings files are as they are.",
      });
    } catch (e) {
      reportError("Could not change this", e);
    } finally {
      setChangingSettings(false);
    }
  }

  /** Put one setting back to what this instance had before the server set it. */
  async function changeBack(one: YourSetting) {
    const id = [one.path, ...one.key].join("\u0000");
    setReverting(id);
    try {
      setSync(await api.changeSettingBack(instance.id, one.path, one.key));
      toast({
        kind: "success",
        title: "Changed back",
        body: "That is yours now: the server will not set it again unless the admin changes that setting afresh.",
      });
    } catch (e) {
      reportError("Could not change that setting back", e);
    } finally {
      setReverting(null);
    }
  }

  /**
   * A re-target applied from the "where else could this run?" dialog has
   * landed. The Mod loader section below holds its own copy of the pair, taken
   * when this tab opened; left alone after a move landed *here*, it would read
   * as an unsaved change and Save would write the old loader back over the one
   * every jar was just rebuilt for. A move that landed on a copy left this
   * instance exactly as it was, so there is nothing to put back.
   */
  function retargetLanded(report: RetargetReport) {
    if (!report.appliedToCopy) {
      setLoader(report.loader as typeof loader);
      setLoaderVersion(report.loaderVersion);
    }
  }

  async function duplicate() {
    setDuplicating(true);
    try {
      const copy = await api.duplicateInstance(instance.id, `${instance.name} copy`);
      await refreshInstances();
      toast({ kind: "success", title: `Created ${copy.name}` });
      navigate({ view: "instance", id: copy.id });
    } catch (e) {
      reportError("Could not duplicate", e);
    } finally {
      setDuplicating(false);
    }
  }

  async function destroy() {
    try {
      await api.deleteInstance(instance.id);
      await refreshInstances();
      toast({ kind: "success", title: `Deleted ${instance.name}` });
      navigate({ view: "library" });
    } catch (e) {
      reportError("Could not delete", e);
      setConfirmDelete(false);
    }
  }

  const set = <K extends keyof InstanceOverrides>(key: K, value: InstanceOverrides[K]) =>
    setOverrides((prev) => ({ ...prev, [key]: value }));

  return (
    <div className={styles.scroll}>
      <div className={styles.form}>
        <p className={styles.saveModel}>
          The fields on this form are written when you press Save, on the bar
          that appears as soon as there is something to write. Choosing a
          picture
          {instance.joined ? ", or either switch under Server," : ""} takes
          effect at once instead.
        </p>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Identity</h2>

          {/* Pictures save the moment they are chosen rather than waiting for
              the Save button: the file is copied on the spot, and showing a
              picture that is not actually set yet would be a lie. */}
          <ImageField
            label="Icon"
            hint="Shown in the sidebar and on the library card. Leave it empty for the generated initials tile."
            path={instance.iconPath}
            onChoose={async (source) => {
              await api.setInstanceImage(instance.id, "icon", source);
              await refreshInstances();
            }}
            onClear={async () => {
              await api.setInstanceImage(instance.id, "icon", null);
              await refreshInstances();
            }}
          />

          <ImageField
            label="Banner"
            hint="The artwork across the top of this instance's page. A modpack's own banner is used when there is none."
            path={instance.bannerPath}
            wide
            onChoose={async (source) => {
              await api.setInstanceImage(instance.id, "banner", source);
              await refreshInstances();
            }}
            onClear={async () => {
              await api.setInstanceImage(instance.id, "banner", null);
              await refreshInstances();
            }}
          />

          <div className={styles.grid2}>
            <div>
              <label className="label" htmlFor="inst-name">
                Name
              </label>
              <input
                id="inst-name"
                className="input"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div>
              <label className="label" htmlFor="inst-group">
                Group
              </label>
              <input
                id="inst-group"
                className="input"
                value={group}
                placeholder="Ungrouped"
                onChange={(e) => setGroup(e.target.value)}
              />
            </div>
          </div>

          <div>
            <label className="label" htmlFor="inst-notes">
              Notes
            </label>
            <textarea
              id="inst-notes"
              className="textarea"
              rows={3}
              value={notes}
              placeholder="What is this instance for?"
              onChange={(e) => setNotes(e.target.value)}
            />
          </div>
        </section>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Mod loader</h2>
          <div className={styles.grid2}>
            <div>
              <label className="label" htmlFor="inst-loader">
                Loader
              </label>
              <select
                id="inst-loader"
                className="select"
                value={loader}
                onChange={(e) => setLoader(e.target.value as typeof loader)}
              >
                {LOADERS.map((l) => (
                  <option key={l.id} value={l.id}>
                    {l.label}
                  </option>
                ))}
              </select>
            </div>
            {loader !== "vanilla" && (
              <div>
                <label className="label" htmlFor="inst-loader-version">
                  Version
                </label>
                <select
                  id="inst-loader-version"
                  className="select"
                  value={loaderVersion}
                  onChange={(e) => setLoaderVersion(e.target.value)}
                >
                  {loaderVersions.length === 0 && (
                    <option value={loaderVersion}>{loaderVersion || "—"}</option>
                  )}
                  {loaderVersions.map((v, i) => (
                    <option key={v} value={v}>
                      {v}
                      {i === 0 ? "  (latest)" : ""}
                    </option>
                  ))}
                </select>
                {/* Said beside the select rather than in place of it: the one
                    option in there is still this instance's own build, and it
                    is still what Save would write. What it is not is the list
                    of builds there are. */}
                {versionsFailed && (
                  <>
                    <p className="hint">
                      The{" "}
                      {LOADERS.find((l) => l.id === loader)?.label ?? loader}{" "}
                      builds for Minecraft {instance.mcVersion} could not be
                      read, so the only one listed is the build this instance
                      already uses. Nothing has changed.
                    </p>
                    <p className="hint">{versionsFailed}</p>
                    <button
                      className="btn btn-sm"
                      onClick={() => setAskVersions((n) => n + 1)}
                    >
                      Try again
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
          {/* The Minecraft version used to be dead text here. It is the one
              thing on this screen nobody can change without re-checking every
              mod, so it asks that question instead of offering a dropdown. */}
          <p className="hint">
            Minecraft{" "}
            <button
              className={styles.askVersion}
              onClick={() => setAsking(true)}
              title="See which Minecraft versions and loaders this instance's mods could run on"
            >
              {instance.mcVersion}
            </button>
            . Changing the loader keeps your mods folder as-is — mods built for
            a different loader will not load.
          </p>
          <button
            className={`btn btn-sm ${styles.ask}`}
            onClick={() => setAsking(true)}
          >
            <Route size={14} />
            Where else could this run?
          </button>
        </section>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Java &amp; performance</h2>

          <div>
            <label className="label" htmlFor="inst-memory">
              Memory
              <span className={styles.inherit}>
                {/* Only when the global figure was actually read. `?? 4096`
                    printed the default as though it were the setting, so a
                    settings read that failed quoted somebody a number they had
                    never chosen and may not be using. */}
                {overrides.memoryMb == null &&
                  config &&
                  ` — using the global ${config.memoryMb} MB`}
              </span>
            </label>
            <div className={styles.memoryRow}>
              <input
                id="inst-memory"
                type="range"
                min={1024}
                max={systemMemory ?? 16384}
                step={512}
                value={overrides.memoryMb ?? config?.memoryMb ?? 4096}
                onChange={(e) => set("memoryMb", Number(e.target.value))}
                className={styles.slider}
              />
              <input
                className={`input ${styles.memoryNumber}`}
                type="number"
                value={overrides.memoryMb ?? ""}
                placeholder={String(config?.memoryMb ?? 4096)}
                onChange={(e) => set("memoryMb", numberOrNull(e.target.value))}
              />
              <span className={styles.unit}>MB</span>
            </div>
            {systemMemory && (
              <p className="hint">
                This machine has {(systemMemory / 1024).toFixed(1)} GB. Giving
                Minecraft more than about half of it usually makes stutter worse,
                not better.
              </p>
            )}
          </div>

          <div>
            <label className="label" htmlFor="inst-jvm">
              JVM arguments
            </label>
            <textarea
              id="inst-jvm"
              className="textarea"
              rows={3}
              value={overrides.javaArgs ?? ""}
              placeholder={config?.javaArgs ?? ""}
              onChange={(e) => set("javaArgs", e.target.value || null)}
              onBlur={(e) => set("javaArgs", textOrNull(e.target.value))}
            />
            <p className="hint">Empty inherits the global arguments.</p>
          </div>

          <div>
            <label className="label" htmlFor="inst-java">
              Java executable
            </label>
            <input
              id="inst-java"
              className="input"
              value={overrides.javaPath ?? ""}
              placeholder="Detected automatically"
              onChange={(e) => set("javaPath", e.target.value || null)}
              onBlur={(e) => set("javaPath", textOrNull(e.target.value))}
            />
          </div>

          {hasLog4Shell(instance.mcVersion) && (
            <Log4ShellSetting
              what="game"
              allowed={overrides.allowLog4shell ?? false}
              onChange={(allowed) => set("allowLog4shell", allowed || null)}
            />
          )}
          <GameSandboxSetting
            instance={instance}
            allowed={overrides.allowUnsandboxed ?? instance.sandboxIsNew}
            onChange={(allowed) =>
              set("allowUnsandboxed", allowed || (instance.sandboxIsNew ? false : null))
            }
            microphone={overrides.allowMicrophone ?? true}
            onMicrophone={(allowed) => set("allowMicrophone", allowed ? null : false)}
          />
        </section>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Window</h2>
          <div className={styles.grid3}>
            <div>
              <label className="label" htmlFor="inst-w">
                Width
              </label>
              <input
                id="inst-w"
                className="input"
                type="number"
                value={overrides.width ?? ""}
                placeholder="854"
                onChange={(e) => set("width", numberOrNull(e.target.value))}
              />
            </div>
            <div>
              <label className="label" htmlFor="inst-h">
                Height
              </label>
              <input
                id="inst-h"
                className="input"
                type="number"
                value={overrides.height ?? ""}
                placeholder="480"
                onChange={(e) => set("height", numberOrNull(e.target.value))}
              />
            </div>
            <label className={styles.checkbox}>
              <input
                type="checkbox"
                checked={overrides.fullscreen ?? false}
                onChange={(e) => set("fullscreen", e.target.checked || null)}
              />
              Start fullscreen
            </label>
          </div>

          <div>
            <label className="label" htmlFor="inst-server">
              Join a server on launch
            </label>
            <input
              id="inst-server"
              className="input"
              value={overrides.quickPlayServer ?? ""}
              placeholder="play.example.com"
              onChange={(e) => set("quickPlayServer", e.target.value || null)}
              onBlur={(e) => set("quickPlayServer", textOrNull(e.target.value))}
            />
            <p className="hint">Needs Minecraft 1.20 or newer.</p>
          </div>
        </section>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Environment</h2>
          <div>
            <label className="label" htmlFor="inst-env">
              Variables
            </label>
            <textarea
              id="inst-env"
              className="textarea"
              rows={4}
              spellCheck={false}
              value={envText}
              placeholder={"MESA_LOADER_DRIVER_OVERRIDE=zink\n__GL_THREADED_OPTIMIZATIONS=0"}
              onChange={(e) => {
                setEnvText(e.target.value);
                set("env", envFromText(e.target.value));
              }}
            />
            <p className="hint">
              One <code>NAME=value</code> per line, set for the game and not
              for Geode. Added to what Geode was started with, which in the
              sandbox is only the part about your screen, sound, graphics and
              language. A line with no <code>=</code> is ignored.
            </p>
          </div>

          <div>
            <label className="label" htmlFor="inst-wrapper">
              Run the game through
            </label>
            <input
              id="inst-wrapper"
              className="input"
              value={overrides.wrapperCommand ?? ""}
              placeholder="gamemoderun"
              onChange={(e) => set("wrapperCommand", e.target.value || null)}
              onBlur={(e) => set("wrapperCommand", textOrNull(e.target.value))}
            />
            <p className="hint">
              A command the game is launched inside —{" "}
              <code>gamemoderun</code>, <code>mangohud</code>,{" "}
              <code>prime-run</code>. Quotes are honoured so a path can hold a
              space; it is not a shell, so anything more belongs in a hook.
            </p>
          </div>
        </section>

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Hooks</h2>
          <div>
            <label className="label" htmlFor="inst-pre">
              Before launch
            </label>
            <input
              id="inst-pre"
              className="input"
              value={overrides.preLaunchCommand ?? ""}
              placeholder="Shell command — a non-zero exit cancels the launch"
              onChange={(e) => set("preLaunchCommand", e.target.value || null)}
              onBlur={(e) => set("preLaunchCommand", textOrNull(e.target.value))}
            />
          </div>
          <div>
            <label className="label" htmlFor="inst-post">
              After exit
            </label>
            <input
              id="inst-post"
              className="input"
              value={overrides.postExitCommand ?? ""}
              placeholder="Shell command"
              onChange={(e) => set("postExitCommand", e.target.value || null)}
              onBlur={(e) => set("postExitCommand", textOrNull(e.target.value))}
            />
          </div>
          <p className="hint">
            Hooks run in the instance's game directory with your shell, and
            outside the sandbox. Do not run a file from the game's folder: a
            mod could have changed it.
          </p>
        </section>

        {instance.joined && (
          <section className={styles.section}>
            <h2 className={styles.sectionTitle}>Server</h2>
            <label
              className={viewStyles.settingToggle}
              title={instance.running ? "Stop the game to change this" : undefined}
            >
              <input
                type="checkbox"
                checked={!instance.serverSideModsOff}
                disabled={changingServerSide || instance.running}
                onChange={(e) => void setServerSideMods(e.target.checked)}
              />
              <span>
                <strong>Server-side mods</strong>
                <span className={viewStyles.settingWhy}>
                  Mods only the server needs. Keep them on to match the server
                  exactly, or turn them off for better performance. This
                  applies straight away, and to everything the server sends
                  later.
                </span>
              </span>
            </label>
            {/* The promise, whether or not this server has any rules: nothing
                of theirs is deleted, and a mod turned back on does not stay
                on — which they would otherwise learn from a Play that takes a
                minute to go wrong. */}
            <p className="hint">{forbiddenPlayerHint()}</p>

            <label
              className={viewStyles.settingToggle}
              title={instance.running ? "Stop the game to change this" : undefined}
            >
              <input
                type="checkbox"
                checked={!instance.serverSettingsOff}
                disabled={changingSettings || instance.running}
                onChange={(e) => void setServerSettings(e.target.checked)}
              />
              <span>
                <strong>Let the server update settings</strong>
                <span className={viewStyles.settingWhy}>
                  {serverSettingsHint(Boolean(instance.serverSettingsOff))}
                </span>
              </span>
            </label>

            {/* Before the panel below, because a failed read is not "the
                server has changed nothing": that answer withdraws the only
                way back from a setting the server pushed, and does it
                without saying anything. */}
            {syncFailed && (
              <div className={styles.lastSync}>
                <span className="label">Last update from the server</span>
                <StatusNote
                  line={{
                    tone: "warn",
                    title: "Could not read the last update from the server",
                    detail:
                      "So neither what it changed nor the way back from it is listed here. Nothing has been changed by this — your settings files are as they were.",
                  }}
                />
                <p className="hint">{syncFailed}</p>
                <button
                  className="btn btn-sm"
                  style={{ alignSelf: "flex-start" }}
                  onClick={() => setAskSync((n) => n + 1)}
                >
                  Try again
                </button>
              </div>
            )}

            {/* What the last update actually changed. A list, because a
                setting and what it used to be cannot be read off a toast that
                is gone in four seconds — and only the settings this instance
                had changed itself get a row, since one that still held the
                server's own value is not news. */}
            {sync && (
              <div className={styles.lastSync}>
                <span className="label">Last update from the server</span>
                <StatusNote line={lastSyncLine(sync)} />
                {sync.yours.length > 0 && (
                  <ul className={styles.settings}>
                    {sync.yours.map((one) => {
                      const id = [one.path, ...one.key].join("\u0000");
                      return (
                        <li className={styles.setting} key={id}>
                          <span className={styles.settingWhat}>
                            {yourSetting(one)}
                          </span>
                          <button
                            className="btn btn-sm"
                            disabled={reverting !== null || instance.running}
                            title={
                              instance.running
                                ? "Stop the game first — it rewrites its own settings when it closes"
                                : undefined
                            }
                            onClick={() => void changeBack(one)}
                          >
                            {reverting === id && (
                              <Loader2 size={14} className="spin" />
                            )}
                            Change it back
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            )}
          </section>
        )}

        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Manage</h2>
          <div className={styles.manageRow}>
            <button
              className="btn"
              onClick={duplicate}
              disabled={duplicating || instance.running}
              title={
                instance.running
                  ? "Stop the game first. It has this instance's worlds open, so a copy of them would be missing pieces."
                  : undefined
              }
            >
              {duplicating ? <Loader2 size={14} className="spin" /> : <Copy size={14} />}
              Duplicate
            </button>
            <button
              className="btn"
              onClick={() => setExporting(true)}
              title="Pick a format, choose what travels, and see what each mod will do before anything is written"
            >
              <PackageOpen size={14} />
              Export
            </button>
            <div style={{ flex: 1 }} />
            <button
              className="btn btn-danger"
              onClick={() => setConfirmDelete(true)}
              disabled={instance.running}
              title={instance.running ? "Stop the game first" : undefined}
            >
              <Trash2 size={14} />
              Delete instance
            </button>
          </div>
        </section>
      </div>

      {dirty && (
        <div className={"save-bar"}>
          <span className="save-hint">
            Unsaved: {changed.join(", ")}.
            {loaderChanged &&
              " Saving stores the choice; the loader itself is set up the next time you press Play."}
          </span>
          <button
            className="btn"
            onClick={() => {
              setName(instance.name);
              setGroup(instance.group ?? "");
              setNotes(instance.notes);
              setLoader(instance.loader);
              setLoaderVersion(instance.loaderVersion);
              setOverrides(instance.overrides);
              setEnvText(envToText(instance.overrides.env));
            }}
          >
            Discard
          </button>
          <button className="btn btn-primary" onClick={save} disabled={saving}>
            {saving && <Loader2 size={14} className="spin" />}
            Save changes
          </button>
        </div>
      )}

      {exporting && (
        <ExportModal instance={instance} onClose={() => setExporting(false)} />
      )}

      {asking && (
        <ReplanModal
          instance={instance}
          onApplied={retargetLanded}
          onClose={() => setAsking(false)}
        />
      )}

      {confirmDelete && (
        <Modal
          title={`Delete ${instance.name}?`}
          subtitle="This removes the instance folder, including its worlds, configs and mods. Nothing is backed up first, and it cannot be undone."
          onClose={() => setConfirmDelete(false)}
          // 460 is the width of the world-delete dialog this one now refers to:
          // the same question asked about more, asked at the same size.
          width={460}
          footer={
            <>
              <button className="btn" onClick={() => setConfirmDelete(false)}>
                Cancel
              </button>
              <button className="btn btn-danger" onClick={destroy}>
                Delete permanently
              </button>
            </>
          }
        >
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
      )}
    </div>
  );
}
