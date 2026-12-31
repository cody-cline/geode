import { useEffect, useState } from "react";
import type { CSSProperties } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import clsx from "clsx";
import {
  ArrowLeft,
  FolderOpen,
  Loader2,
  Play,
  Square,
  Clock,
  ExternalLink,
  Package,
  Link2 as LinkIcon,
  UserRound,
} from "lucide-react";

import AccountsModal from "../components/AccountsModal";
import ExportModal from "../components/ExportModal";
import InstanceIcon from "../components/InstanceIcon";
import PackLinkBuildModal from "../components/PackLinkBuildModal";
import ServerLinkModal from "../components/ServerLinkModal";
import ShareMenu from "../components/ShareMenu";
import StopGameModal from "../components/StopGameModal";
import SyncChip from "../components/SyncChip";
import type { ShareItem } from "../components/ShareMenu";
import Browse from "./Browse";
import ContentTab from "./instance/ContentTab";
import GraphTab from "./instance/GraphTab";
import LogsTab from "./instance/LogsTab";
import PackTab from "./instance/PackTab";
import SettingsTab from "./instance/SettingsTab";
import WorldsTab from "./instance/WorldsTab";
import { useBackHandler } from "../lib/useBackHandler";
import { launchInstance, openFolder } from "../lib/actions";
import { hashHue, relativeTime } from "../lib/format";
import { HELD_SAYS, instanceHeld } from "../lib/held";
import { rovingKey } from "../lib/rovingFocus";
import { formatDuration, useStore } from "../lib/store";
import { EXPORT_FORMATS, linkAddress } from "../lib/share";
import { playedElsewhere, syncSentence } from "../lib/sync";
import { LOADERS } from "../lib/types";
import type { ContentKind, PackFormat } from "../lib/types";

import styles from "./InstanceView.module.css";

const TABS = [
  { id: "content", label: "Content" },
  { id: "worlds", label: "Worlds" },
  { id: "graph", label: "Dependencies" },
  { id: "pack", label: "Pack" },
  { id: "logs", label: "Logs" },
  { id: "settings", label: "Settings" },
] as const;

type TabId = (typeof TABS)[number]["id"];

/** An instance has one folder worth graphing, so there is no choice to offer. */
const MODS_ONLY: ContentKind[] = ["mod"];

/**
 * The tab each instance was last left on.
 *
 * `App` builds a fresh `InstanceView` per id, which is what keeps one
 * instance's dialogs and drafts out of the next one's screen — and took the
 * tab with it. Somebody comparing two instances' mods went back to the second
 * one and landed on Content again every time. The route's own `tab` cannot
 * answer for them: the sidebar row and the library card both navigate without
 * one, which is exactly the case this is for. A route that *does* name a tab
 * still wins, because that is somebody being sent somewhere specific.
 *
 * Keyed by id, for the session only, as `ServerView` keeps its own. Where you
 * had a screen open is not worth a line in anybody's config file.
 */
const lastTab = new Map<string, TabId>();

export default function InstanceView({
  id,
  tab,
  sub,
}: {
  id: string;
  tab?: string;
  sub?: string;
}) {
  const instances = useStore((s) => s.instances);
  const loaded = useStore((s) => s.instancesLoaded);
  const navigate = useStore((s) => s.navigate);
  const progress = useStore((s) => s.progress[`launch:${id}`]);
  const held = useStore((s) => instanceHeld(s.progress, id));
  const sync = useStore((s) => s.sync.instances[id]);
  const logs = useStore((s) => s.logs[id]);
  const accounts = useStore((s) => s.accounts);

  const [active, setActive] = useState<TabId>(() => {
    if (TABS.some((t) => t.id === tab)) return tab as TabId;
    return lastTab.get(id) ?? "content";
  });
  // Written here rather than at the places that set the tab, so a new one
  // cannot forget to — the same arrangement `ServerView` keeps.
  useEffect(() => {
    lastTab.set(id, active);
  }, [id, active]);
  // The initialiser above runs once, and `App` keys this view by id alone, so
  // navigating to a tab of the instance already open used to change nothing
  // at all — the route said `logs`, the screen stayed on Content, and whoever
  // sent you there looked like it had done nothing. Only when the route names
  // a tab: a navigation that names none is the sidebar or a card, and those
  // mean "open this instance", not "put me back on Content".
  useEffect(() => {
    if (tab && TABS.some((t) => t.id === tab)) setActive(tab as TabId);
  }, [tab]);
  // Browsing happens inside the instance rather than navigating to the global
  // Browse view, so the sidebar stays put and the destination stays obvious.
  const [browsing, setBrowsing] = useState(false);
  const [exportAs, setExportAs] = useState<PackFormat | null>(null);
  const [makingLink, setMakingLink] = useState(false);
  const [linking, setLinking] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  // Stopping is SIGKILL, so it asks here exactly as it does on the library
  // card — one warning written once, in `StopGameModal`.
  const [stopping, setStopping] = useState(false);

  // Export was only reachable from the instance's own Settings tab, which is
  // the last place somebody looks when they want to hand a pack to a friend.
  // The formats come from the one table that describes them, so a format
  // added there appears here without this list knowing it exists.
  const shareItems: ShareItem[] = [
    { kind: "group", label: "Save a file" },
    // No icon on these four. All four carried the same cube, which says they
    // are the same thing — and the whole reason there are four is that they are
    // not. Four *different* glyphs would only have hidden that: there is no
    // icon vocabulary for a Modrinth pack against a CurseForge one, Lucide
    // carries neither mark, and a box, an archive and a stack of layers are
    // three shapes a reader has to learn that encode nothing. What tells these
    // rows apart is the format's name and its extension, and the row prints
    // both already. So the one item in this menu that is not a file keeps its
    // glyph and these have none: having an icon at all is now the difference,
    // which is one somebody can actually see.
    ...(Object.keys(EXPORT_FORMATS) as PackFormat[]).map((format) => ({
      kind: "item" as const,
      label: EXPORT_FORMATS[format].filter,
      hint: `.${EXPORT_FORMATS[format].ext}`,
      onSelect: () => setExportAs(format),
    })),
    // The rule is the whole separation. This half had a "Make a link" heading
    // too, sitting about twenty pixels above its only item, "Make a link…" —
    // the same words twice in a menu four items tall. "Save a file" above
    // stays, because it names a category the four rows under it do not: they
    // name formats. `ShareMenu` draws a heading without announcing it, so a
    // heading that only repeats its item is drawn for nobody.
    { kind: "rule" },
    {
      kind: "item",
      label: "Make a link\u2026",
      icon: <LinkIcon size={14} />,
      onSelect: () => setMakingLink(true),
    },
  ];
  // A temporary way in, until the export dialog in the Settings tab offers it
  // beside the other export options. It calls the same two commands.

  // Browsing is a place you came from the instance to, so back returns to it
  // rather than leaving the instance altogether.
  useBackHandler(browsing, () => setBrowsing(false));

  const instance = instances.find((i) => i.id === id);

  // The instance can disappear from under us (deleted in another view, or on
  // another computer, which can have been the last one there was).
  useEffect(() => {
    if (loaded && !instance) navigate({ view: "library" });
  }, [loaded, instance, navigate]);

  if (!instance) {
    return (
      <div className={styles.loading}>
        <Loader2 size={20} className="spin" />
      </div>
    );
  }

  const loaderLabel = LOADERS.find((l) => l.id === instance.loader)?.label;
  const preparing = Boolean(progress) && !instance.running;
  const elsewhere = playedElsewhere(sync);
  // Copying comes and goes with every change, and a line that did would move
  // the tabs each time. The chip says that one.
  const standing = sync?.state === "copying" ? null : syncSentence(sync);

  if (browsing) {
    return <Browse lockedInstance={instance} onDone={() => setBrowsing(false)} />;
  }

  const pack = instance.pack;

  // An uploaded banner wins; a pack's own artwork is a default, not a lock.
  const hero = instance.bannerPath
    ? convertFileSrc(instance.bannerPath)
    : (pack?.bannerUrl ?? pack?.iconUrl ?? null);
  const hue = hashHue(instance.id);

  // A pack tab only where there is a pack, so the arrows step through the tabs
  // this instance actually has rather than the six in the table.
  const shownTabs = TABS.filter((t) => t.id !== "pack" || Boolean(pack?.projectId));
  const tabIds = shownTabs.map((t) => t.id);

  return (
    <>
      <div
        className={clsx(styles.hero, hero && styles.heroArt)}
        data-thing={`instance:${id}`}
      >
        {hero ? (
          <img className={styles.heroImg} src={hero} alt="" />
        ) : (
          <span
            className={clsx(styles.heroImg, styles.heroWash)}
            style={
              {
                "--hero-hue-from": hue,
                "--hero-hue-to": (hue + 55) % 360,
              } as CSSProperties
            }
          />
        )}
        <span className={styles.heroScrim} />

        <button
          className={styles.back}
          onClick={() => navigate({ view: "library" })}
          aria-label="Back to library"
        >
          <ArrowLeft size={17} />
        </button>

        <header className={styles.header}>
        <InstanceIcon instance={instance} size={64} radius={16} />

        <div className={styles.headText}>
          <h1 className={styles.name}>{instance.name}</h1>
          <div className={styles.meta}>
            <span>Minecraft {instance.mcVersion}</span>
            {instance.loader !== "vanilla" && (
              <span className="badge badge-accent">
                {loaderLabel} {instance.loaderVersion}
              </span>
            )}
            {pack &&
              (pack.pageUrl ? (
                <button
                  className={clsx("badge", styles.packLink)}
                  onClick={() => void openUrl(pack.pageUrl!)}
                  title={`Open ${pack.name} on ${pack.provider ?? "its page"}`}
                >
                  <Package size={10} />
                  {pack.name} {pack.version}
                  <ExternalLink size={9} />
                </button>
              ) : (
                <span className="badge">
                  <Package size={10} />
                  {pack.name} {pack.version}
                </span>
              ))}
            {instance.joined && (
              <button
                className={clsx("badge", styles.packLink)}
                onClick={() => setLinking(true)}
                title="Its mods come from this server. Click to change the link."
              >
                <LinkIcon size={10} />
                Linked to {linkAddress(instance.joined)}
              </button>
            )}
            <SyncChip sync={sync} />
          </div>
          {pack?.summary && <p className={styles.packSummary}>{pack.summary}</p>}
          <div className={styles.stats}>
            <span>
              <Clock size={11} />
              {/* Three states, not two. `played` is whole seconds and the
                  launcher sets `last_played` whatever happens, so a run that
                  died in under a second — a bad mod, a missing native —
                  leaves nought seconds beside a timestamp, and this row
                  printed "Never played" next to "Last played 2 minutes ago".
                  The Library card already falls back the same way. */}
              {instance.playSeconds > 0
                ? formatDuration(instance.playSeconds)
                : instance.lastPlayed
                  ? "Under a minute"
                  : "Never played"}
            </span>
            {instance.lastPlayed && <span>Last played {relativeTime(instance.lastPlayed)}</span>}
          </div>
        </div>

        <div className={styles.headActions}>
          <button className="btn" onClick={() => void openFolder("instance", id)}>
            <FolderOpen size={15} />
            Folder
          </button>
          <ShareMenu items={shareItems} />
          {instance.running ? (
            <button className="btn btn-danger" onClick={() => setStopping(true)}>
              <Square size={13} fill="currentColor" />
              Stop
            </button>
          ) : accounts.length === 0 ? (
            /* The precondition is known before the click, so the button says
               what is actually missing instead of being a Play that fails.
               It used to toast "add an account first" into the bottom-right
               corner while the only way to do that was the sidebar in the
               opposite one — a dead end with the remedy off screen. */
            <button className="btn btn-primary" onClick={() => setSigningIn(true)}>
              <UserRound size={14} />
              Sign in to play
            </button>
          ) : (
            <button
              className="btn btn-primary"
              onClick={() => void launchInstance(instance)}
              disabled={preparing || held || elsewhere !== undefined}
              title={held ? HELD_SAYS : elsewhere}
            >
              {preparing ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <Play size={14} fill="currentColor" />
              )}
              {preparing ? "Preparing…" : "Play"}
            </button>
          )}
        </div>
        </header>
      </div>
      {standing && <p className={styles.standing}>{standing}</p>}

      {/* The same tab set the server view carries, and said the same way —
          the two screens are deliberately alike, and until now they were alike
          to the eye and not to a screen reader. The role goes straight on the
          nav because this strip holds tabs and nothing else; the server's
          needed a wrapper, since its Clear button shares the row. One tab stop
          for the strip, arrows between the tabs from there. */}
      <nav
        className={styles.tabs}
        role="tablist"
        aria-label="Instance sections"
        onKeyDown={(e) => {
          const next = rovingKey(e, tabIds);
          if (next) setActive(next);
        }}
      >
        {shownTabs.map((t) => (
          <button
            key={t.id}
            id={`instance-tab-${t.id}`}
            className={clsx(styles.tab, active === t.id && styles.tabActive)}
            onClick={() => setActive(t.id)}
            role="tab"
            aria-selected={active === t.id}
            aria-controls="instance-tabpanel"
            tabIndex={active === t.id ? 0 : -1}
            data-roving={t.id}
          >
            {t.label}
            {t.id === "logs" && logs && logs.length > 0 && (
              <span className={styles.tabCount}>{logs.length}</span>
            )}
          </button>
        ))}
      </nav>

      {/* One panel that swaps, since the tabs are local state rather than
          routes, so every tab points at this element and it names the tab it
          is showing.

          Not a tab stop of its own. A panel earns one when there is nothing
          inside it to reach, which is the only way a keyboard gets into a
          scrolling region with no controls — but this element neither scrolls
          nor is ever empty: all six tabs open with a strip, a toolbar or a
          form, and the panels that really do scroll are inside them and
          answer for themselves. The stop it used to take was in front of every
          one of those, with a focus ring drawn as a rule across the whole top
          edge of the screen. */}
      <div
        className={styles.body}
        id="instance-tabpanel"
        role="tabpanel"
        aria-labelledby={`instance-tab-${active}`}
      >
        {active === "content" && (
          <ContentTab instance={instance} onBrowse={() => setBrowsing(true)} />
        )}
        {active === "worlds" && <WorldsTab instance={instance} />}
        {active === "graph" && (
          <GraphTab id={instance.id} source="instance" folders={MODS_ONLY} />
        )}
        {active === "pack" && <PackTab instance={instance} />}
        {active === "logs" && <LogsTab instanceId={id} openOn={sub} />}
        {active === "settings" && <SettingsTab instance={instance} />}
      </div>

      {exportAs && (
        <ExportModal
          instance={instance}
          startWith={exportAs}
          onClose={() => setExportAs(null)}
        />
      )}
      {makingLink && <PackLinkBuildModal onClose={() => setMakingLink(false)} />}
      {linking && instance.joined && (
        <ServerLinkModal
          instance={instance}
          joined={instance.joined}
          onClose={() => setLinking(false)}
        />
      )}
      {signingIn && <AccountsModal onClose={() => setSigningIn(false)} />}
      {stopping && (
        <StopGameModal instance={instance} onClose={() => setStopping(false)} />
      )}
    </>
  );
}
