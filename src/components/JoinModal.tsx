import { useEffect, useRef, useState } from "react";
import clsx from "clsx";
import { AlertTriangle, ArrowRight, Loader2, Package, Search, UserRound } from "lucide-react";

import AccountsModal from "./AccountsModal";
import Modal from "./Modal";
import StatusNote from "./StatusNote";
import { api, errorMessage } from "../lib/api";
import {
  DEFAULT_SHARE_PORT,
  existingLine,
  joinInput,
  joinStep,
  listingLine,
  outcomeLine,
  settingsFact,
  settingsLine,
  signInLine,
  verificationLine,
} from "../lib/share";
import type { JoinForm, JoinRequest } from "../lib/share";
import { useStore } from "../lib/store";
import { LOADERS } from "../lib/types";
import type { JoinOutcome, JoinPreview } from "../lib/types";

import viewStyles from "../views/ServerView.module.css";
import styles from "./JoinModal.module.css";

/** `neoforge` as NeoForge, `paper` as Paper — ids are for machines. */
function softwareName(id: string): string {
  const loader = LOADERS.find((l) => l.id === id);
  if (loader) return loader.label;
  return id ? id[0].toUpperCase() + id.slice(1) : id;
}

/**
 * Joining a server someone shared: look it up, show what it is, and import it
 * only when the player says so.
 *
 * A link can arrive from any web page or any program on the machine, and
 * importing fetches jars that run as code, so nothing is downloaded or written
 * until the player has seen what the server says it is and how sure Geode is
 * that it is talking to the right machine. Looking a server up is a single
 * read, so a link that opened Geode is looked up straight away.
 */
export default function JoinModal({
  request,
  onClose,
}: {
  request: JoinRequest;
  onClose: () => void;
}) {
  const [form, setForm] = useState<JoinForm>({
    mode: "link",
    link: request.link ?? "",
    address: "",
    code: "",
  });
  const [preview, setPreview] = useState<JoinPreview | null>(null);
  const [looking, setLooking] = useState(false);
  const [importing, setImporting] = useState(false);
  /** Saving a replaced password onto the instance already joined from this server. */
  const [relinking, setRelinking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** Whether the server's server-side mods arrive turned on. Asked afresh for each server looked up. */
  const [includeServerSide, setIncludeServerSide] = useState(true);
  /** An import that made its instance but came back with problems. */
  const [outcome, setOutcome] = useState<JoinOutcome | null>(null);
  const [signingIn, setSigningIn] = useState(false);
  const accounts = useStore((s) => s.accounts.length);
  const accountsUnread = useStore((s) => s.accountsError !== null);
  const signIn = signInLine(accounts, accountsUnread);

  // Each lookup's number, so an answer for what the form said before an edit
  // is dropped instead of shown against what it says now.
  const lookups = useRef(0);
  const looked = useRef(false);

  const input = joinInput(form);
  // Any edit throws the preview away, so the input on screen is the one that
  // was looked up.
  const typed = input !== null && "address" in input;
  const step = joinStep(preview, outcome);
  // Work this dialog started and has not finished. The spinner goes on the
  // button that was pressed; everything else only locks, because a form edited
  // under a running import or relink would be describing another server.
  const busy = importing || relinking;

  async function lookUp() {
    if (!input || busy) return;
    const id = ++lookups.current;
    setLooking(true);
    setError(null);
    setPreview(null);
    try {
      const found = await api.previewJoin(input);
      if (id === lookups.current) {
        setPreview(found);
        setIncludeServerSide(true);
      }
    } catch (e) {
      if (id === lookups.current) setError(errorMessage(e));
    } finally {
      if (id === lookups.current) setLooking(false);
    }
  }

  // Once, for the link this dialog was opened with. StrictMode runs effects
  // twice on mount and the ref survives that, so the server is asked once.
  useEffect(() => {
    if (looked.current || !request.link) return;
    looked.current = true;
    void lookUp();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function edit(patch: Partial<JoinForm>) {
    lookups.current++;
    setForm((was) => ({ ...was, ...patch }));
    setPreview(null);
    setLooking(false);
    setError(null);
  }

  async function importPack() {
    if (!preview || busy) return;
    const { navigate, refreshInstances, reportError, toast } = useStore.getState();
    // Whether this is still the dialog on screen. It may have been closed, or
    // replaced by a newer link, while the download ran — the import finishes
    // either way, but only the dialog still showing should move the view.
    const current = () => useStore.getState().join === request;

    setImporting(true);
    setError(null);
    let joined: JoinOutcome;
    try {
      // What the player approved goes back with the link, so a pack that has
      // come to describe something else by the time it downloads is refused.
      joined = await api.joinServer(preview.link, preview.info, includeServerSide);
    } catch (e) {
      // Nothing was made: an import that gets as far as an instance comes back
      // as an outcome, problems and all. So this is safe to try again, from a
      // fresh look at the server — the likeliest reason to be refused is a
      // pack that changed since this preview.
      if (current()) {
        setError(errorMessage(e));
        setPreview(null);
        setImporting(false);
      } else {
        reportError(`Could not import ${preview.info.name}`, e);
      }
      return;
    }

    const { instance, problems } = joined;
    await refreshInstances();
    if (current()) navigate({ view: "instance", id: instance.id });
    if (problems.length === 0) {
      toast({
        kind: "success",
        title: `Imported ${instance.name}`,
        body: `From ${preview.address}.`,
      });
      if (current()) onClose();
    } else if (current()) {
      // Kept open over the instance, listing what still needs the player, and
      // with nothing left to import: another import would be another instance.
      setOutcome(joined);
      setImporting(false);
    } else {
      toast({
        kind: "error",
        title: `Imported ${instance.name}, with problems`,
        body: problems.join(" "),
      });
    }
  }

  async function openExisting() {
    if (!preview?.existing || busy) return;
    const { navigate, refreshInstances, reportError } = useStore.getState();
    // A link for a server whose password was replaced is the only way the
    // player gets the new one, so it is saved before the instance is opened —
    // and if it cannot be, the dialog stays put rather than sending them to an
    // instance that will never hear from its server again.
    if (preview.existing.passwordChanged) {
      setRelinking(true);
      try {
        await api.relinkJoinedInstance(preview.existing.id, preview.link);
        await refreshInstances();
      } catch (e) {
        reportError("Could not save the new password", e);
        setRelinking(false);
        return;
      }
      setRelinking(false);
    }
    navigate({ view: "instance", id: preview.existing.id });
    onClose();
  }

  const info = preview?.info;
  const loader = info ? softwareName(info.loader) : "";
  /** What importing will add to the player's multiplayer list, if anything. */
  const willList = info ? listingLine(info) : null;
  /** What the server's settings files will do to the player's, if it sends any. */
  const willReplace = info ? settingsLine(info) : null;

  // In place of this dialog and not on top of it: Escape closes every dialog
  // that is mounted, and what has been typed and looked up here is kept.
  if (signingIn) return <AccountsModal onClose={() => setSigningIn(false)} />;

  if (step === "done") {
    return (
      <Modal
        title="Join a server"
        subtitle="Get a shared server's pack from its admin's Geode, ready to play."
        onClose={onClose}
        width={540}
        footer={
          <button className="btn btn-primary" onClick={onClose}>
            Done
          </button>
        }
      >
        {outcome && (
          <>
            <StatusNote line={outcomeLine(outcome)} />
            <ul className={styles.problems}>
              {outcome.problems.map((problem, i) => (
                <li key={i}>{problem}</li>
              ))}
            </ul>
          </>
        )}
      </Modal>
    );
  }

  return (
    <Modal
      title="Join a server"
      subtitle="Get a shared server's pack from its admin's Geode, ready to play."
      onClose={onClose}
      width={540}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            {importing ? "Close" : "Cancel"}
          </button>
          {step === "lookUp" && (
            <button
              className="btn btn-primary"
              onClick={() => void lookUp()}
              disabled={!input || looking}
            >
              {looking ? <Loader2 size={14} className="spin" /> : <Search size={14} />}
              Look up
            </button>
          )}
          {step === "import" && (
            <button
              className="btn btn-primary"
              onClick={() => void importPack()}
              disabled={busy}
            >
              {importing && <Loader2 size={14} className="spin" />}
              Import
            </button>
          )}
          {step === "openExisting" && (
            <>
              <button className="btn" onClick={() => void importPack()} disabled={busy}>
                {importing && <Loader2 size={14} className="spin" />}
                Import a second copy
              </button>
              <button
                className="btn btn-primary"
                onClick={() => void openExisting()}
                disabled={busy}
              >
                {relinking ? <Loader2 size={14} className="spin" /> : <ArrowRight size={14} />}
                Open instance
              </button>
            </>
          )}
        </>
      }
    >
      {signIn && (
        <>
          <StatusNote line={signIn} />
          <button
            className={clsx("btn btn-sm", styles.signIn)}
            onClick={() => setSigningIn(true)}
            disabled={busy}
          >
            <UserRound size={13} />
            Sign in
          </button>
        </>
      )}

      <div className={styles.modes} role="tablist">
        {(
          [
            ["link", "Link"],
            ["address", "Address and password"],
          ] as const
        ).map(([mode, label]) => (
          <button
            key={mode}
            role="tab"
            aria-selected={form.mode === mode}
            className={clsx(styles.mode, form.mode === mode && styles.modeActive)}
            onClick={() => edit({ mode })}
            disabled={busy}
          >
            {label}
          </button>
        ))}
      </div>

      {form.mode === "link" ? (
        <div>
          <label className="label" htmlFor="join-link">
            Link
          </label>
          <input
            id="join-link"
            className={clsx("input", styles.mono)}
            value={form.link}
            placeholder="Paste the link you were sent"
            spellCheck={false}
            autoComplete="off"
            disabled={busy}
            onChange={(e) => edit({ link: e.target.value })}
            data-enter="field"
            onKeyDown={(e) => {
              // Claimed, so `Modal` does not press the footer's primary
              // on the same press this looks the link up with.
              if (e.key !== "Enter") return;
              e.preventDefault();
              void lookUp();
            }}
          />
          <p className="hint">The link a server&apos;s admin copied from Geode.</p>
        </div>
      ) : (
        <div>
          <div className={styles.pair}>
            <div>
              <label className="label" htmlFor="join-address">
                Address
              </label>
              <input
                id="join-address"
                className="input"
                value={form.address}
                placeholder="play.example.com:25590"
                spellCheck={false}
                autoComplete="off"
                disabled={busy}
                onChange={(e) => edit({ address: e.target.value })}
                data-enter="field"
                onKeyDown={(e) => {
                  // Claimed, so `Modal` does not press the footer's primary
                  // on the same press this looks the link up with.
                  if (e.key !== "Enter") return;
                  e.preventDefault();
                  void lookUp();
                }}
              />
            </div>
            <div>
              <label className="label" htmlFor="join-code">
                Password
              </label>
              <input
                id="join-code"
                className={clsx("input", styles.mono)}
                value={form.code}
                placeholder="GEODE-XXXXX-XXXXX"
                spellCheck={false}
                autoComplete="off"
                disabled={busy}
                onChange={(e) => edit({ code: e.target.value })}
                data-enter="field"
                onKeyDown={(e) => {
                  // Claimed, so `Modal` does not press the footer's primary
                  // on the same press this looks the link up with.
                  if (e.key !== "Enter") return;
                  e.preventDefault();
                  void lookUp();
                }}
              />
            </div>
          </div>
          {/* Once looked up, the verification note below says this itself. */}
          {!preview && (
            <p className="hint">
              Type the port too, unless it is {DEFAULT_SHARE_PORT}. Without a
              link there is nothing to check a first connection against, so
              Geode trusts it, and holds this address to that certificate once
              you import, for as long as an instance you joined from it is
              still there. Ask the admin for the link if you can.
            </p>
          )}
        </div>
      )}

      {looking && (
        <p className={styles.pending}>
          <Loader2 size={13} className="spin" />
          Asking the server what it shares…
        </p>
      )}

      {error && (
        <>
          <div className={styles.error} role="alert">
            <AlertTriangle size={15} />
            <span>{error}</span>
          </div>
          {/* Every refusal lands here — a wrong password, an address nothing
              answered, a pack that changed under an import — so this has to be
              true of all of them: none of them keeps anything, and looking the
              server up again is the whole of the retry. A server with no room
              for another preview or download is the one worth waiting out, and
              says so in its own words. */}
          <p className="hint">
            Nothing here was kept, so looking the server up again is the whole
            of the retry. A server that says it is busy is answering other
            players, and a moment later usually works.
          </p>
        </>
      )}

      {preview && info && (
        <>
          <div className={styles.pack}>
            <div className={styles.packHead}>
              <span className={styles.packIcon}>
                <Package size={16} />
              </span>
              <span className={styles.packName}>{info.name}</span>
            </div>
            <dl className={styles.facts}>
              <dt>Minecraft</dt>
              <dd>{info.mcVersion}</dd>
              <dt>Loader</dt>
              <dd>
                {loader}
                {info.loaderVersion && ` ${info.loaderVersion}`}
              </dd>
              <dt>Mods</dt>
              <dd>{info.mods === 0 ? "None" : info.mods}</dd>
              {/* Beside Mods because it is the other thing the import writes
                  into the instance, and the one nothing here used to name. */}
              <dt>Settings</dt>
              <dd>{settingsFact(info)}</dd>
              <dt>Server</dt>
              <dd>{softwareName(info.serverKind)}</dd>
              {/* Two addresses, named apart. The pack comes from the first;
                  the game connects to the second, and a player who reads one
                  for the other types a port nothing answers on. */}
              <dt>Pack from</dt>
              <dd className={styles.mono}>{preview.address}</dd>
              {info.listing && (
                <>
                  <dt>Play on</dt>
                  <dd className={styles.mono}>{info.listing.address}</dd>
                </>
              )}
            </dl>
          </div>

          {info.serverMods > 0 && (
            <label className={viewStyles.settingToggle}>
              <input
                type="checkbox"
                checked={includeServerSide}
                disabled={busy}
                onChange={(e) => setIncludeServerSide(e.target.checked)}
              />
              <span>
                <strong>Include server-side mods ({info.serverMods})</strong>
                <span className={viewStyles.settingWhy}>
                  Mods only the server needs. Keep them to match the server
                  exactly, or turn them off for better performance. You can
                  change this later in the instance&apos;s Settings.
                </span>
              </span>
            </label>
          )}

          <StatusNote line={verificationLine(preview.verified, typed)} />

          {/* Both said before Import rather than after: the multiplayer list
              is the one thing an import writes outside the instance's own
              folders, and the settings files are the admin's copies landing on
              top of the player's. */}
          {willReplace && <StatusNote line={willReplace} />}

          {willList && <StatusNote line={willList} />}

          {preview.existing && <StatusNote line={existingLine(preview.existing)} />}

          <StatusNote
            line={{
              tone: "warn",
              title: "Do not import this unless you trust whoever runs the server",
              detail:
                "Its mods are programs, and they can do anything on this computer that you can. Whoever runs it can add or change mods later, and Geode installs those when you press Play.",
            }}
          />
        </>
      )}
    </Modal>
  );
}
