import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import clsx from "clsx";
import {
  AlertTriangle,
  ArrowLeft,
  Blocks,
  Hammer,
  Loader2,
  Package,
  Plus,
  RefreshCw,
  Server as ServerIcon,
  Trash2,
} from "lucide-react";

import PlanPacks from "./PlanPacks";
// The two sentences a target card says about its coverage, and the verdict
// that colours it. Kept in the re-target dialog because that is the screen
// that learned what each number means; both screens draw the same card.
import { coverageLine, coversWhole } from "../components/ReplanModal";
import type { PlanSource } from "../components/PlanSourceTabs";
import ProjectPanel from "../components/ProjectPanel";
import Browse from "./Browse";
import { RunsOn } from "../components/Where";
import { api, errorMessage } from "../lib/api";
import { providerLabel, releaseDates, titleCase } from "../lib/format";
import {
  chosenTarget,
  editPlan,
  inTurn,
  lastPicked,
  modKey,
  pickVersion,
  openScreens,
  planModFromProject,
  putBack,
  targetKey,
} from "../lib/plan";
import type { PlanScreen } from "../lib/plan";
import { useBackHandler } from "../lib/useBackHandler";
import { useStore } from "../lib/store";
import { LOADERS } from "../lib/types";
import type {
  Fit,
  Loader,
  ModFit,
  Plan,
  PlanMod,
  PlanResolution,
  PlanTarget,
  Project,
} from "../lib/types";

import styles from "./PlanView.module.css";

/** Loaders have fixed capitalisation ("NeoForge"), so never title-case them. */
function loaderLabel(id: string): string {
  return LOADERS.find((l) => l.id === id)?.label ?? titleCase(id);
}

/**
 * What each verdict is called on screen. A native fit says nothing — it is the
 * normal case, and a chip on every row would drown the ones that matter.
 */
const FIT_LABEL: Record<Fit, string> = {
  native: "",
  nearVersion: "other version",
  connector: "via Connector",
  connectorNear: "Connector, other version",
  missing: "no build",
};

export default function PlanView({ id }: { id: string }) {
  const navigate = useStore((s) => s.navigate);
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);
  const refreshInstances = useStore((s) => s.refreshInstances);
  const refreshServers = useStore((s) => s.refreshServers);

  const [plan, setPlan] = useState<Plan | null>(null);
  /**
   * Why the plan could not be opened, when it could not.
   *
   * `plan` staying null is the loading branch, so a read that gave up left
   * this view spinning — claiming to be fetching a plan nobody is fetching,
   * with the toast gone in nine seconds and nothing on screen to say
   * otherwise. Navigating away and back runs the same failing read into the
   * same spinner.
   */
  const [openFailed, setOpenFailed] = useState<string | null>(null);
  /**
   * Bumped by Try again on that failure.
   *
   * The plan is read in the effect below, and until it lands there is no
   * header and no rail — so unlike a failed resolve, which Re-check in the
   * header already re-runs, there is nothing on screen that could ask again.
   * It is in that effect's dependencies for no other reason, which is also
   * the reason not to tidy it out of them: the button goes dead.
   */
  const [attempt, setAttempt] = useState(0);
  const [resolution, setResolution] = useState<PlanResolution | null>(null);
  /**
   * Why the resolve did not answer, when it did not.
   *
   * `resolution` staying null cannot tell the two apart on its own, and the
   * branch that reads it states a conclusion rather than an absence — so the
   * difference between "nothing runs these mods" and "nobody could ask" is the
   * difference between a verdict and a guess wearing one.
   */
  const [resolveFailed, setResolveFailed] = useState<string | null>(null);
  const [dates, setDates] = useState<Map<string, string>>(new Map());
  const [resolving, setResolving] = useState(false);
  // The pick is held by name rather than by place in the list: removing a mod
  // re-ranks every target, and the one being built towards must stay chosen.
  const [picked, setPicked] = useState<string | null>(() => lastPicked.get(id) ?? null);
  const chosen = chosenTarget(resolution?.targets, picked);
  const [showOthers, setShowOthers] = useState(false);
  const [opened, setOpened] = useState<Project | null>(null);
  const openSeq = useRef(0);
  const closeMod = useCallback(() => setOpened(null), []);
  const [adding, setAdding] = useState(false);
  const [addSource, setAddSource] = useState<PlanSource>("mods");
  const [building, setBuilding] = useState(false);
  const [buildingServer, setBuildingServer] = useState(false);
  /** Where a server built from this runs. */
  const [host, setHost] = useState<string | null>(null);
  const [name, setName] = useState("");

  // Adding takes over the view, so back should come out of it rather than
  // leaving the plan behind entirely.
  useBackHandler(adding, () => setAdding(false));

  // Guards against a slow resolve landing after a newer one.
  const resolveSeq = useRef(0);

  // The plan as it is now, for the undo a removal leaves behind: that undo
  // outlives the render that made it, and reading `plan` out of the closure it
  // was created in would make it a snapshot. Two removals in a row and the
  // first Undo would write back a list that still held the second mod. It
  // outlives the whole screen too, which is what `openScreens` below is for.
  const latest = useRef<Plan | null>(null);
  useEffect(() => {
    latest.current = plan;
  }, [plan]);

  const resolve = useCallback(async () => {
    const seq = ++resolveSeq.current;
    setResolving(true);
    try {
      const found = await api.resolvePlan(id);
      if (seq !== resolveSeq.current) return;
      setResolution(found);
      setResolveFailed(null);
    } catch (e) {
      if (seq === resolveSeq.current) {
        reportError("Could not work out a version", e);
        setResolveFailed(errorMessage(e));
      }
    } finally {
      if (seq === resolveSeq.current) setResolving(false);
    }
  }, [id, reportError]);

  useEffect(() => {
    let cancelled = false;
    // A fresh attempt is not the last one's failure, so the spinner comes back
    // while this one is in flight rather than the retry button sitting there
    // looking unpressed.
    setOpenFailed(null);
    // In turn, because the last visit to this plan can have left a save behind
    // that has not landed yet, and what is on disk before it does still holds
    // the mod that visit took off.
    inTurn(id, async () => {
      const loaded = await api.getPlan(id);
      // A plan saved before mods were matched to Modrinth can still hold
      // CurseForge entries for mods that live on both — including two rows
      // for the same mod. Saving is what re-checks that, and merges the
      // duplicates it resolves; a failure here just leaves the plan as it is.
      if (!cancelled && loaded.mods.some((mod) => mod.provider === "curseforge")) {
        return api.savePlan(loaded).catch(() => loaded);
      }
      return loaded;
    })
      .then((plan) => {
        if (cancelled) return;
        setPlan(plan);
        setName(plan.name);
        // Answering the plan's whole question on open is the point of the
        // view; the backend caches per project, so reopening is nearly free.
        if (plan.mods.length > 0) void resolve();
      })
      .catch((e) => {
        if (cancelled) return;
        reportError("Could not open that plan", e);
        setOpenFailed(errorMessage(e));
      });
    return () => {
      cancelled = true;
    };
  }, [id, attempt, resolve, reportError]);

  // Snapshots included, because the resolver offers whatever these mods
  // publish for and some of them publish for a snapshot — a candidate with no
  // date beside it is the one row nobody can place in time. The manifest not
  // answering costs the dates and nothing else, so it is not reported: this
  // screen's own answer does not depend on it.
  useEffect(() => {
    let cancelled = false;
    api
      .listGameVersions(true)
      .then((versions) => !cancelled && setDates(releaseDates(versions)))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // Two mods taken off in quick succession are two saves in flight at once.
  // They are sent in turn, and only the newest answer is put on screen: an
  // older one still holds the mod that was removed after it was asked for.
  const saveSeq = useRef(0);

  const commit = useCallback(
    async (next: Plan, reResolve: boolean) => {
      const seq = ++saveSeq.current;
      setPlan(next);
      try {
        const saved = await inTurn(id, () => api.savePlan(next));
        if (seq === saveSeq.current) setPlan(saved);
        if (reResolve) {
          if (next.mods.length > 0) await resolve();
          else setResolution(null);
        }
      } catch (e) {
        reportError("Could not save the plan", e);
      }
    },
    [id, resolve, reportError],
  );

  useEffect(() => {
    const screen: PlanScreen = {
      edit: (change) => {
        const now = latest.current;
        const next = now && change(now);
        if (next) void commit(next, true);
        return now !== null;
      },
      show: (saved) => {
        setPlan(saved);
        void resolve();
      },
    };
    openScreens.set(id, screen);
    return () => {
      if (openScreens.get(id) === screen) openScreens.delete(id);
    };
  }, [id, commit, resolve]);

  const addMods = (incoming: PlanMod[]) => {
    if (!plan) return;
    const present = new Set(plan.mods.map(modKey));
    const fresh = incoming.filter((mod) => !present.has(modKey(mod)));
    if (fresh.length === 0) return;
    void commit({ ...plan, mods: [...plan.mods, ...fresh] }, true);
  };

  /**
   * Take one mod off the plan, with the way back in the toast.
   *
   * No dialog: this is a row in a list of rows, and asking every time would
   * make the common case the expensive one. The undo is what makes that safe,
   * so it has to put the mod back *exactly* — the stored entry, icon and slug
   * included, at the index it came from. The rail's blocker rows call this
   * with a mod built out of a verdict, which has neither, so the entry is
   * looked up here rather than taken from the argument. And it inserts into
   * the list as it is at the moment Undo is pressed, not into the one that was
   * on screen when the toast was written, which by then may be another screen's.
   */
  const removeMod = (mod: PlanMod) => {
    if (!plan) return;
    const key = modKey(mod);
    const index = plan.mods.findIndex((m) => modKey(m) === key);
    if (index < 0) return;
    const removed = plan.mods[index];
    void commit(
      { ...plan, mods: plan.mods.filter((m) => modKey(m) !== key) },
      true,
    );
    toast({
      kind: "info",
      title: `Removed ${removed.name}`,
      action: {
        label: "Undo",
        run: () =>
          void editPlan(id, (now) => putBack(now, removed, index), api).catch(
            (e) => reportError(`Could not put ${removed.name} back`, e),
          ),
      },
    });
  };

  /** A plan stores a name and an id, so the panel's facts are asked for here. */
  const openMod = async (mod: PlanMod) => {
    const seq = ++openSeq.current;
    try {
      const project = await api.getProject(mod.provider, mod.projectId);
      if (seq === openSeq.current) setOpened(project);
    } catch (e) {
      if (seq === openSeq.current) reportError(`Could not open ${mod.name}`, e);
    }
  };

  const present = useMemo(
    () => new Set((plan?.mods ?? []).map(modKey)),
    [plan],
  );

  const target: PlanTarget | undefined = resolution?.targets[chosen];

  const openedKey = opened && `${opened.provider}:${opened.id}`;
  const openedMod = plan?.mods.find((m) => modKey(m) === openedKey);
  const openedFit = target?.fits.find((f) => modKey(f) === openedKey)?.fit;
  // Through Connector it is the mod's Fabric builds that run here.
  const openedLoader =
    openedFit === "connector" || openedFit === "connectorNear"
      ? "fabric"
      : target?.loader;
  const openedTarget = useMemo(
    () =>
      openedLoader && target
        ? { loader: openedLoader as Loader, mcVersion: target.gameVersion }
        : undefined,
    [openedLoader, target?.gameVersion],
  );

  // Ranked again, the chosen card can be far down a long list: bring it into
  // view there, or the pick looks forgotten. Only on a new ranking, since a
  // card somebody has just clicked is already under their pointer.
  const othersList = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const card = othersList.current?.children[chosen - 1];
    if (card instanceof HTMLElement) othersList.current!.scrollTop = card.offsetTop;
  }, [resolution]);

  /** This target's verdict for each mod, keyed so rows can look themselves up. */
  const verdicts = useMemo(() => {
    const map = new Map<string, ModFit>();
    for (const fit of target?.fits ?? []) map.set(modKey(fit), fit);
    return map;
  }, [target]);

  /** A build reads the plan off disk, so a mod just taken off has to be gone. */
  const allSaved = () => inTurn(id, async () => {});

  async function build() {
    if (!plan || !target) return;
    setBuilding(true);
    try {
      await allSaved();
      const report = await api.buildPlan(
        plan.id,
        target.loader,
        target.gameVersion,
        plan.name,
      );
      await refreshInstances();
      toast({
        kind: "success",
        title: `Built ${report.instanceName}`,
        body: `${loaderLabel(target.loader)} ${target.gameVersion} · ${report.installed.length} files installed.`,
      });
      if (report.skipped.length > 0) {
        toast({
          kind: "error",
          title: `${report.skipped.length} could not be installed`,
          body: report.skipped.join("; "),
        });
      }
      navigate({ view: "instance", id: report.instanceId });
    } catch (e) {
      await refreshInstances();
      reportError("Could not build the plan", e);
    } finally {
      setBuilding(false);
    }
  }

  async function buildServer() {
    if (!plan || !target) return;
    setBuildingServer(true);
    try {
      await allSaved();
      const report = await api.createServerFromPlan(
        plan.id,
        target.loader,
        target.gameVersion,
        host,
        `${plan.name} server`,
      );
      await refreshServers();
      toast({
        kind: "success",
        title: `Built ${report.serverName}`,
        body: `${report.installed.length} files installed.`,
      });
      // Left-out mods are the interesting half: saying which ones went
      // missing is the difference between a smaller server and a puzzle.
      if (report.skipped.length > 0) {
        toast({
          kind: "info",
          title: `${report.skipped.length} left out`,
          body: report.skipped.slice(0, 4).join("; "),
        });
      }
      navigate({ view: "server", id: report.serverId });
    } catch (e) {
      reportError("Could not build a server from this plan", e);
    } finally {
      setBuildingServer(false);
    }
  }

  if (!plan) {
    // Before the spinner, because a read that has given up is not a read in
    // progress. Neither this screen's header nor its rail exists yet in this
    // state, so a spinner left up is the whole view: nothing to read, nothing
    // to press, and no way back in except the sidebar.
    return openFailed ? (
      <div className={styles.loading}>
        <div className={styles.empty}>
          <AlertTriangle size={34} className={styles.emptyIcon} />
          <p>
            Could not open this plan, which is not the same as it being gone.
            Nothing has been changed or removed — the plan was not read, so what
            is on it is unknown.
          </p>
          {/* On its own line, the way the rail says the same kind of thing
              below: it is the backend's sentence, and a refusal that states a
              fact is a lowercase fragment with no full stop. */}
          <p className={styles.emptyHint}>{openFailed}</p>
          <button className="btn" onClick={() => setAttempt((n) => n + 1)}>
            Try again
          </button>
        </div>
      </div>
    ) : (
      <div className={styles.loading}>
        <Loader2 size={20} className="spin" />
      </div>
    );
  }

  // Adding takes over the whole view rather than squeezing into a rail: this
  // is the browse experience, filters and all, and it needs the room. Packs
  // are a sibling of it, not a panel inside it — opening one has a list of its
  // own to show.
  if (adding) {
    return addSource === "packs" ? (
      <PlanPacks
        name={plan.name}
        inPlan={present}
        onAdd={addMods}
        onDone={() => setAdding(false)}
        source={addSource}
        onSource={setAddSource}
      />
    ) : (
      <Browse
        onDone={() => setAdding(false)}
        plan={{
          name: plan.name,
          inPlan: present,
          onAdd: (projects) => addMods(projects.map(planModFromProject)),
          source: addSource,
          onSource: setAddSource,
        }}
      />
    );
  }

  const blockers = (target?.fits ?? []).filter((f) => f.fit === "missing");

  /**
   * One candidate, drawn the way the re-target dialog draws it so the two
   * screens cannot say one thing two ways.
   *
   * Only the best one is on screen until somebody asks for the rest. A rail of
   * rows all reading "All 2 mods run here" under a version number hands the
   * loader-and-version decision back to the person a plan exists to make it
   * for, and the ranking that put the first row first is the part worth
   * showing.
   */
  function targetCard(option: PlanTarget, index: number) {
    const date = dates.get(option.gameVersion);
    // The denominator is the whole plan, not the part of it the resolver got
    // an answer about. A mod that publishes nothing downloadable, or that
    // nobody could ask about, never reaches `fits` — so counting against
    // `fits` alone printed "All 2 mods run here" on a card two inches under
    // the header's "3 mods", which is the one mod nobody can say anything
    // about rounded quietly out of the total. It is named under "Could not be
    // checked" below and gets a clause of its own here instead, so every
    // number on this line counts out of the same denominator the header uses.
    // Worded the way the re-target dialog's `coverageLine` words it, for the
    // same reason the cards themselves are shared.
    const unchecked = resolution?.unresolved.length ?? 0;
    // Both read off the re-target dialog's own two functions rather than a
    // second copy of them here. The card's colour and its border are the
    // sentence in another register — `.coverage` is amber, `.coverageFull`
    // dims it to nothing, `.targetIncomplete` dashes the edge — and a copy
    // is what let them disagree: gated on `missing` alone, one unchecked jar
    // left the card quiet and solid over text reading "2 of 3 mods run here
    // — 1 not checked". The two screens draw the same card out of the same
    // stylesheet, so they say the same sentence from the same arithmetic.
    const full = coversWhole(option, unchecked);
    return (
      <button
        key={targetKey(option)}
        className={clsx(
          styles.target,
          index === 0 && styles.targetLead,
          index === chosen && styles.targetChosen,
          !full && styles.targetIncomplete,
        )}
        onClick={() => {
          setPicked(targetKey(option));
          lastPicked.set(id, targetKey(option));
        }}
      >
        {/* Version first, loader after it — the same card the re-target dialog
            draws, and it must stay the same one so the two screens cannot say
            one thing two ways. The release date follows them because the
            number alone no longer says which way round two of them go: 26.3 is
            newer than 1.21.11, and nothing about the two strings tells anybody
            that. */}
        <span className={styles.targetHead}>
          <span className={styles.targetVersion}>{option.gameVersion}</span>
          <span className={styles.targetLoader}>
            {loaderLabel(option.loader)}
          </span>
          {date && <span className={styles.targetDate}>{date}</span>}
          {index === 0 && <span className={styles.best}>best</span>}
        </span>

        <span
          className={clsx(
            styles.coverage,
            full && styles.coverageFull,
          )}
        >
          {coverageLine(option, unchecked)}
        </span>

        {(option.connector > 0 || option.near > 0) && (
          <span className={styles.compromises}>
            {option.connector > 0 && (
              <span className={clsx(styles.fit, styles.connector)}>
                <Blocks size={10} />
                {option.connector} via Connector
              </span>
            )}
            {option.near > 0 && (
              <span className={clsx(styles.fit, styles.nearVersion)}>
                {option.near} other version
              </span>
            )}
          </span>
        )}
      </button>
    );
  }

  return (
    <>
      <header className={styles.header}>
        <button
          className={styles.back}
          onClick={() => navigate({ view: "plans" })}
          aria-label="Back to plans"
        >
          <ArrowLeft size={17} />
        </button>

        <input
          className={styles.name}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onBlur={() => name.trim() && name !== plan.name && commit({ ...plan, name }, false)}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="Plan name"
        />

        <span className={styles.count}>
          {plan.mods.length} mod{plan.mods.length === 1 ? "" : "s"}
        </span>

        <div className={styles.headActions}>
          <button
            className="btn"
            onClick={() => void resolve()}
            disabled={resolving || plan.mods.length === 0}
            title="Check which loader and version can run this"
          >
            {resolving ? (
              <Loader2 size={14} className="spin" />
            ) : (
              <RefreshCw size={14} />
            )}
            Re-check
          </button>
          <button className="btn btn-primary" onClick={() => setAdding(true)} data-offer>
            <Plus size={14} />
            Add mods
          </button>
        </div>
      </header>

      <div className={styles.body}>
        <div className={styles.list}>
          {plan.mods.length === 0 ? (
            <div className={styles.empty}>
              <Package size={34} className={styles.emptyIcon} />
              <p>Nothing in this plan yet.</p>
              <p className={styles.emptyHint}>
                Add mods by searching, or copy them wholesale out of an instance
                or a published modpack. Versions come later — Geode picks those
                once it knows the whole list.
              </p>
              <button className="btn btn-primary" onClick={() => setAdding(true)}>
                <Plus size={14} />
                Add mods
              </button>
            </div>
          ) : (
            plan.mods.map((mod) => {
              const verdict = verdicts.get(modKey(mod));
              const fit = verdict?.fit ?? "native";
              return (
                <div
                  key={modKey(mod)}
                  className={clsx(
                    styles.row,
                    fit === "missing" && styles.rowMissing,
                  )}
                  onClick={() => void openMod(mod)}
                  data-menu
                >
                  <span className={styles.icon}>
                    {mod.iconUrl ? (
                      <img src={mod.iconUrl} alt="" loading="lazy" />
                    ) : (
                      <Package size={15} />
                    )}
                  </span>

                  <span className={styles.rowText}>
                    {/* The click bubbles to the row; the button is for the keyboard. */}
                    <button className={styles.rowName} data-menu-label="Open">
                      {mod.name}
                    </button>
                    {mod.version && (
                      <span className={styles.rowWhere}>
                        Version {mod.version.number}, picked by you
                      </span>
                    )}
                    {verdict && fit === "missing" && (
                      <span className={styles.rowWhere}>
                        {verdict.elsewhere && verdict.elsewhere.length > 0
                          ? `Runs on ${verdict.elsewhere.join(", ")}`
                          : "No build anywhere"}
                      </span>
                    )}
                    {verdict?.viaVersion && fit !== "missing" && (
                      <span className={styles.rowWhere}>
                        Using its {verdict.viaVersion} build
                      </span>
                    )}
                  </span>

                  {/* Spelled out, the way the Content tab and Browse spell it.
                      A plan mod's provider is one of three, so "modrinth or
                      else CurseForge" labels a SpigotMC row CurseForge — and
                      "MR" and "Modrinth" were the same provider two screens
                      apart, to save a few pixels on a row that has them. */}
                  <span className={clsx("badge", `badge-${mod.provider}`)}>
                    {providerLabel(mod.provider)}
                  </span>

                  {verdict && fit !== "native" && (
                    <span className={clsx(styles.fit, styles[fit])}>
                      {(fit === "connector" || fit === "connectorNear") && (
                        <Blocks size={10} />
                      )}
                      {fit === "missing" && <AlertTriangle size={10} />}
                      {FIT_LABEL[fit]}
                    </span>
                  )}

                  <button
                    className={styles.remove}
                    onClick={(e) => {
                      e.stopPropagation();
                      removeMod(mod);
                    }}
                    title={`Remove ${mod.name}`}
                    aria-label={`Remove ${mod.name}`}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              );
            })
          )}
        </div>

        <aside className={styles.rail}>
          <h2 className={styles.railTitle}>Where this can run</h2>

          {plan.mods.length === 0 ? (
            <p className={styles.railNote}>
              Add some mods and Geode will work out which loader and Minecraft
              version can run all of them.
            </p>
          ) : resolving && !resolution ? (
            <div className={styles.railSkeletons}>
              {Array.from({ length: 3 }, (_, i) => (
                <div key={i} className="skeleton" style={{ height: 74 }} />
              ))}
            </div>
          ) : resolveFailed ? (
            /* Before the verdict, because the verdict is a computed answer and
               this is the absence of one. `resolvePlan` asks Modrinth and
               CurseForge about every mod on the plan, so one unreachable
               provider used to produce "No loader and version combination runs
               any of these mods" — a confident conclusion about a list that is
               very likely fine, plus an instruction to go and audit it. The
               plan is an evening's collecting; the resolve is a network call.
               Re-check in the header is already live in this state. */
            <>
              <p className={styles.railNote}>
                Could not work out which versions run these mods, so nothing
                here is a verdict on the list. Re-check above once the reason
                below is sorted.
              </p>
              {/* On its own line because it is the backend's sentence, not
                  this screen's, and a refusal that states a fact is written
                  as a lowercase fragment with no full stop — which runs
                  straight into the next sentence if it is set inline. */}
              <p className={styles.railWhy}>{resolveFailed}</p>
            </>
          ) : !resolution || resolution.targets.length === 0 ? (
            <p className={styles.railNote}>
              No loader and version combination runs any of these mods. Check
              the mod list beside this for mods with no usable build.
            </p>
          ) : (
            <>
              <div className={styles.targets}>
                {targetCard(resolution.targets[0], 0)}

                {/* Every candidate is still reachable — this is a summary, not
                    a filter, and a target left off the rail is a target nobody
                    can choose. Collapsed, and counted in the summary so the
                    number of other answers is readable without opening it. It
                    opens by itself when the chosen one is in it, which
                    removing a mod or coming back to the plan can do, and
                    choosing the best one again leaves it as it is: whoever
                    does that is still comparing. */}
                {resolution.targets.length > 1 && (
                  <details
                    className={styles.others}
                    open={showOthers || chosen > 0}
                    onToggle={(e) => setShowOthers(e.currentTarget.open)}
                  >
                    <summary>
                      {resolution.targets.length - 1} other
                      {resolution.targets.length === 2 ? "" : "s"}, best first
                    </summary>
                    <div className={styles.othersList} ref={othersList}>
                      {resolution.targets
                        .slice(1)
                        .map((option, index) => targetCard(option, index + 1))}
                    </div>
                  </details>
                )}
              </div>

              {target && target.connector > 0 && (
                <p className={styles.soft}>
                  <Blocks size={12} />
                  <span>
                    {target.connector} mod{target.connector === 1 ? "" : "s"}{" "}
                    here {target.connector === 1 ? "has" : "have"} no{" "}
                    {loaderLabel(target.loader)} build, so{" "}
                    {target.connector === 1 ? "it runs" : "they run"} on
                    Sinytra Connector. That works, but it is a compatibility
                    layer — a target without it is the safer pack.
                  </span>
                </p>
              )}

              {target && target.near > 0 && (
                <p className={styles.soft}>
                  <AlertTriangle size={12} />
                  <span>
                    {target.near} mod{target.near === 1 ? "" : "s"} would use a
                    build from a neighbouring version. Usually fine on Fabric,
                    less reliable on Forge and NeoForge.
                  </span>
                </p>
              )}

              {blockers.length > 0 && (
                <section className={styles.blockers}>
                  <h3 className={styles.blockTitle}>
                    Remove to use this target
                  </h3>
                  {blockers.map((blocker) => (
                    <div key={modKey(blocker)} className={styles.blocker}>
                      {/* The name and the button, and nothing else: every row
                          here is a row of the list beside it, which already
                          says where that mod does run. Both panes are on
                          screen at once, so printing it twice made the second
                          copy the one nobody reads. */}
                      <span className={styles.blockText}>
                        <span className={styles.blockName}>{blocker.name}</span>
                      </span>
                      <button
                        className="btn btn-sm"
                        onClick={() =>
                          removeMod({
                            provider: blocker.provider,
                            projectId: blocker.projectId,
                            name: blocker.name,
                          })
                        }
                      >
                        Remove
                      </button>
                    </div>
                  ))}
                </section>
              )}

              {resolution.unresolved.length > 0 && (
                <section className={styles.blockers}>
                  <h3 className={styles.blockTitle}>Could not be checked</h3>
                  {resolution.unresolved.map((mod) => (
                    <div key={modKey(mod)} className={styles.blocker}>
                      <span className={styles.blockText}>
                        <span className={styles.blockName}>{mod.name}</span>
                        <span className={styles.blockWhere}>{mod.reason}</span>
                      </span>
                    </div>
                  ))}
                </section>
              )}

              {resolution.warnings.map((warning) => (
                <p key={warning} className={styles.warning}>
                  <AlertTriangle size={12} />
                  <span>{warning}</span>
                </p>
              ))}
            </>
          )}

          {target && (
            <div className={styles.builds}>
              <button
                className={clsx("btn btn-primary", styles.build)}
                onClick={build}
                disabled={building}
                title={`Create a ${loaderLabel(target.loader)} ${target.gameVersion} instance and install the plan`}
              >
                {building ? (
                  <Loader2 size={14} className="spin" />
                ) : (
                  <Hammer size={14} />
                )}
                Build on {loaderLabel(target.loader)} {target.gameVersion}
              </button>

              <button
                className={clsx("btn", styles.buildAlt)}
                onClick={buildServer}
                disabled={buildingServer}
                title="Create a server at this target and install the plan's mods, keeping the client-only ones in Client mods for players"
              >
                {buildingServer ? (
                  <Loader2 size={14} className="spin" />
                ) : (
                  <ServerIcon size={14} />
                )}
                Build as a server
              </button>
              <RunsOn value={host} onChange={setHost} />
            </div>
          )}
        </aside>
      </div>

      {opened && (
        <ProjectPanel
          project={opened}
          onClose={closeMod}
          onRequestInstall={(project) => addMods([planModFromProject(project)])}
          target={openedTarget}
          planMode
          added={Boolean(openedMod)}
          picked={openedMod?.version}
          onPickVersion={
            openedMod &&
            ((version) => {
              const next = pickVersion(plan, modKey(openedMod), version);
              if (next) void commit(next, true);
            })
          }
        />
      )}
    </>
  );
}
