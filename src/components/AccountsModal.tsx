import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import clsx from "clsx";
import {
  AlertTriangle,
  Check,
  Copy,
  ExternalLink,
  Loader2,
  Trash2,
  UserPlus,
} from "lucide-react";

import AccountAvatar from "./AccountAvatar";
import Modal from "./Modal";
import { api, errorMessage } from "../lib/api";
import { useStore } from "../lib/store";
import type { Account, DeviceCodeStart } from "../lib/types";

import styles from "./AccountsModal.module.css";

export default function AccountsModal({ onClose }: { onClose: () => void }) {
  const accounts = useStore((s) => s.accounts);
  // `?? false` would read a settings file nobody managed to open as a build
  // with no client id, and say so — a statement about which Geode this is,
  // from a read that failed. Null means unknown, and unknown gets its own
  // sentence below.
  const hasClientId = useStore((s) =>
    s.config ? s.config.hasClientId : null,
  );
  const configUnread = useStore((s) => !s.config && Boolean(s.configError));
  const refreshAccounts = useStore((s) => s.refreshAccounts);
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);

  const [pending, setPending] = useState<DeviceCodeStart | null>(null);
  const [signingIn, setSigningIn] = useState(false);
  // Why a sign-in failure is kept here and not left to its toast: the call
  // below only settles once the person has finished in their browser, so the
  // failure lands in a window they are not looking at. Nine seconds later the
  // toast is gone, and what they come back to is a dialog that looks like it
  // was never used. The backend writes these sentences carefully — Microsoft's
  // own `error_description` among them — so the one place they are worth
  // keeping is the dialog that will be asked to try again.
  const [signInError, setSignInError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [autoCopied, setAutoCopied] = useState(false);
  const [offlineName, setOfflineName] = useState("");
  const [addingOffline, setAddingOffline] = useState(false);
  const [askRemove, setAskRemove] = useState<Account | null>(null);
  const [removing, setRemoving] = useState(false);

  // An offline account plays a copy you already own, so somebody has to have
  // signed in here: Minecraft refuses a Microsoft sign-in without a Java
  // entitlement and a Java profile. `add_offline_account` enforces the same
  // rule — this is so the reason is on screen rather than arriving as an
  // error after a name has been typed.
  const ownsTheGame = accounts.some((a) => a.kind === "microsoft");


  /// Whether the code actually reached the clipboard. Reported rather than
  /// assumed: a webview can refuse a clipboard write that has no user gesture
  /// behind it, and telling somebody their code is copied when it is not
  /// leaves them pasting whatever was there before.
  async function writeCode(code: string): Promise<boolean> {
    try {
      await navigator.clipboard.writeText(code);
      return true;
    } catch {
      return false;
    }
  }

  async function startMicrosoftLogin() {
    setSigningIn(true);
    setAutoCopied(false);
    setSignInError(null);
    try {
      const start = await api.beginMicrosoftLogin();
      setPending(start);
      // The code is the one thing the browser cannot be handed. Microsoft
      // does not return `verification_uri_complete`, and its sign-in page
      // ignores the code as a query parameter — the field is there but a GET
      // leaves it empty — so it has to be pasted. Putting it on the clipboard
      // before the browser opens means the page lands under a paste.
      setAutoCopied(await writeCode(start.userCode));
      await openUrl(start.verificationUri).catch(() => {});

      // This resolves only once the user finishes in their browser.
      const account = await api.completeMicrosoftLogin(start);
      await refreshAccounts();
      toast({ kind: "success", title: `Signed in as ${account.username}` });
      setPending(null);
    } catch (e) {
      reportError("Microsoft sign-in failed", e);
      setSignInError(errorMessage(e));
      setPending(null);
    } finally {
      setSigningIn(false);
    }
  }

  async function addOffline() {
    if (!offlineName.trim()) return;
    setAddingOffline(true);
    try {
      const account = await api.addOfflineAccount(offlineName.trim());
      await refreshAccounts();
      setOfflineName("");
      toast({ kind: "success", title: `Added ${account.username}` });
    } catch (e) {
      reportError("Could not add that account", e);
    } finally {
      setAddingOffline(false);
    }
  }

  async function select(id: string) {
    try {
      await api.setActiveAccount(id);
      await refreshAccounts();
    } catch (e) {
      reportError("Could not switch account", e);
    }
  }

  async function remove(account: Account) {
    setRemoving(true);
    try {
      await api.removeAccount(account.id);
      await refreshAccounts();
      setAskRemove(null);
      toast({ kind: "success", title: `Removed ${account.username}` });
    } catch (e) {
      reportError("Could not remove that account", e);
    } finally {
      setRemoving(false);
    }
  }

  // Asked in place of the list rather than in a dialog on top of it: two
  // Modals open at once both listen for Escape on the document, so one press
  // would dismiss the question and the Accounts dialog under it. Cancel comes
  // straight back.
  //
  // The keys are what make the swap a new dialog rather than the same one with
  // different words in it. Both branches return a `Modal` from the same place,
  // so without them React keeps the panel it already has, and the focus trap —
  // which moves the keyboard into a panel when that panel mounts — never runs.
  // The keyboard would stay on the trash button that has just been unmounted,
  // which is to say on nothing, and Tab from there walks into the screen
  // behind the overlay.
  if (askRemove) {
    return (
      <Modal
        key="remove"
        title={`Remove ${askRemove.username}?`}
        subtitle="This removes a sign-in Geode has stored on this computer. Nothing is changed anywhere else."
        onClose={() => setAskRemove(null)}
        width={520}
        footer={
          <>
            <button className="btn" onClick={() => setAskRemove(null)}>
              Cancel
            </button>
            <button
              className="btn btn-danger"
              onClick={() => void remove(askRemove)}
              disabled={removing}
            >
              {removing && <Loader2 size={14} className="spin" />}
              Remove the account
            </button>
          </>
        }
      >
        <p className={styles.confirm}>
          {askRemove.kind === "microsoft"
            ? "Getting it back means another round trip through Microsoft's device-code page. Your worlds and instances are untouched either way — Microsoft hands back the same UUID, so the player they name is the same one."
            : "Adding the same name back gives the same account: an offline UUID is derived from the name, so the worlds and inventories under it are untouched."}
          {accounts.length === 1 &&
            " It is also the only account here, and Geode cannot launch anything without one."}
          {accounts.length > 1 &&
            askRemove.kind === "microsoft" &&
            accounts.filter((a) => a.kind === "microsoft").length === 1 &&
            " It is also the only Microsoft account here, so your offline accounts will not play until you add one again."}
        </p>
      </Modal>
    );
  }

  return (
    <Modal
      key="accounts"
      title="Accounts"
      subtitle="Sign in with Microsoft to play online, or add an offline account for single-player and LAN."
      onClose={onClose}
      width={520}
    >
      {accounts.length > 0 && (
        <div className={styles.list}>
          {accounts.map((account) => (
            <div
              key={account.id}
              className={clsx(styles.account, account.active && styles.active)}
              data-menu
            >
              <button
                className={styles.pick}
                onClick={() => select(account.id)}
                data-menu-label={`Play as ${account.username}`}
              >
                <AccountAvatar account={account} size={32} />
                <span className={styles.meta}>
                  <span className={styles.name}>{account.username}</span>
                  <span className={styles.kind}>
                    {account.kind === "microsoft" ? "Microsoft" : "Offline"}
                    {account.needsReauth && " · needs sign-in again"}
                  </span>
                </span>
                {account.active && <Check size={15} className={styles.check} />}
              </button>
              <button
                className="btn btn-ghost btn-icon btn-sm"
                onClick={() => setAskRemove(account)}
                title="Remove"
                aria-label={`Remove ${account.username}`}
              >
                <Trash2 size={14} />
              </button>
            </div>
          ))}
        </div>
      )}

      {pending ? (
        <div className={styles.deviceCode}>
          <p className={styles.deviceLead}>
            {autoCopied ? (
              <>
                Copied. Paste it at <strong>{pending.verificationUri}</strong>:
              </>
            ) : (
              <>
                Enter this code at <strong>{pending.verificationUri}</strong>:
              </>
            )}
          </p>
          <div className={styles.codeRow}>
            <code className={styles.code}>{pending.userCode}</code>
            <button
              className="btn btn-sm"
              onClick={() => {
                void (async () => {
                  if (await writeCode(pending.userCode)) {
                    setAutoCopied(true);
                    setCopied(true);
                    setTimeout(() => setCopied(false), 1800);
                    return;
                  }
                  setAutoCopied(false);
                  toast({
                    kind: "error",
                    title: "Could not reach the clipboard",
                    body: "Select the code above and copy it by hand.",
                  });
                })();
              }}
            >
              {copied ? <Check size={13} /> : <Copy size={13} />}
              {copied ? "Copied" : "Copy"}
            </button>
            <button
              className="btn btn-sm"
              onClick={() => void openUrl(pending.verificationUri)}
            >
              <ExternalLink size={13} />
              Open
            </button>
          </div>
          <p className={styles.deviceNext}>
            Then sign in there with the Microsoft account that owns Minecraft:
            Java Edition, and come back here.
          </p>
          <p className={styles.deviceWait}>
            <Loader2 size={13} className="spin" />
            Waiting for you to finish in the browser…
          </p>
        </div>
      ) : (
        <div className={styles.section}>
          {/* The backend's own sentence, unwrapped. These arrive in both of
              this app's registers — "sign-in was declined" states a fact,
              "the sign-in code expired — start over" says what to do — and
              either one reads as itself above the button it is about. A lead
              glued in front would double up with the half that already
              carries one. */}
          {signInError && (
            <div className={styles.error} role="alert">
              <AlertTriangle size={15} />
              <span>{signInError}</span>
            </div>
          )}
          {/* Before the first account only. The code and the trip through the
              browser are the part nobody expects, and somebody who has been
              through it once does not need it explained again. */}
          {accounts.length === 0 && hasClientId === true && (
            <ol className={styles.steps}>
              <li>
                Press the button below. Your browser opens Microsoft&apos;s
                page, and Geode shows you a code.
              </li>
              <li>
                Paste the code there, then sign in with the Microsoft account
                that owns Minecraft: Java Edition.
              </li>
              <li>Come back here. Your name appears once you are signed in.</li>
            </ol>
          )}
          {ownsTheGame || hasClientId !== false ? (
            <button
              className="btn btn-primary"
              onClick={startMicrosoftLogin}
              disabled={signingIn || hasClientId !== true}
              style={{ width: "100%" }}
            >
              {signingIn ? <Loader2 size={14} className="spin" /> : <UserPlus size={15} />}
              Sign in with Microsoft
            </button>
          ) : null}
          {hasClientId === false && (
            <p className={styles.noteLine}>
              Microsoft sign-in is unavailable in this copy of Geode.
            </p>
          )}
          {configUnread && (
            <p className={styles.noteLine}>
              Geode could not read its settings, so whether this copy can sign
              in with Microsoft is not known here. Settings says what went
              wrong.
            </p>
          )}
        </div>
      )}

      <hr className="divider" />

      <div>
        <label className="label" htmlFor="offline-name">
          Offline account
        </label>
        {/* Above the field and the button it locks, not under them. It sat
            below, where it read as general help about offline accounts rather
            than as the reason these two are grey — and a reason that arrives
            after the control has been tried is not a reason. */}
        {!ownsTheGame && (
          <p className={styles.gate}>
            Add a Microsoft account first. An offline account plays a copy of
            Minecraft you already own, so it only works while the account that
            owns it is here too.
          </p>
        )}
        <div className={styles.offlineRow}>
          <input
            id="offline-name"
            className="input"
            placeholder="Username"
            value={offlineName}
            maxLength={16}
            disabled={!ownsTheGame}
            onChange={(e) => setOfflineName(e.target.value)}
            data-enter="field"
            onKeyDown={(e) => {
              // Claimed: without this `Modal` presses the footer's
              // primary after this adds the account, adding it twice.
              if (e.key !== "Enter") return;
              e.preventDefault();
              addOffline();
            }}
          />
          <button
            className="btn"
            onClick={addOffline}
            disabled={!ownsTheGame || !offlineName.trim() || addingOffline}
          >
            Add
          </button>
        </div>
        {ownsTheGame && (
          <p className="hint">
            Offline accounts work for single-player and LAN. Servers with
            online mode enabled will reject them.
          </p>
        )}
      </div>
    </Modal>
  );
}
