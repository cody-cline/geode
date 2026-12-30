import { revealItemInDir } from "@tauri-apps/plugin-opener";

import { api, errorMessage } from "./api";
import { useStore } from "./store";
import { isBehind } from "./sync";
import type { Instance, Server } from "./types";

/**
 * Launch an instance, doing the account check up front so the failure is a
 * one-line toast rather than a stack of download progress that dead-ends.
 */
export async function launchInstance(instance: Instance, offline = false, anyway = false) {
  const { accounts, toast, reportError, refreshInstances } = useStore.getState();

  if (accounts.length === 0) {
    toast({
      kind: "error",
      title: "No account",
      body: "Add a Microsoft account before launching.",
    });
    return;
  }

  if (!anyway && olderCopyAsked(instance, offline)) return;

  try {
    const result = await api.launchInstance(instance.id, undefined, offline, anyway);
    await refreshInstances();
    toast({ kind: "success", title: `Launching ${instance.name}` });
    // After the launch toast, not instead of it: the game is on its way either
    // way, and these are about what its server did or could not be asked.
    if (result.notices.length > 0) {
      toast({
        kind: "info",
        title: `About ${instance.name}`,
        body: result.notices.join(" "),
      });
    }
  } catch (e) {
    // A launch gets what the other computer has first, which can go away in the
    // middle of it, or not fit here. What is here can still be played.
    if (!anyway && olderCopyAsked(instance, offline, true)) {
      await refreshInstances();
      return;
    }
    // A launch that could not sign in has a way past it: play as this account
    // offline, keeping its own name and UUID. Asked as a dialog rather than
    // taken quietly, and only when there is something to offer — the launch
    // leaves that behind at the step that could not renew the sign-in, so
    // nothing here reads error text to guess what went wrong, and a failure
    // about something else leaves nothing to take.
    if (!offline && (await offlinePlayOffered(instance, errorMessage(e), anyway))) {
      await refreshInstances();
      return;
    }
    reportError(`Could not launch ${instance.name}`, e);
    await refreshInstances();
  }
}

/** Raise the dialog if another computer has newer changes, and say whether it did. */
function olderCopyAsked(instance: Instance, offline: boolean, tried = false): boolean {
  const sync = useStore.getState().sync.instances[instance.id];
  const failed = tried && sync?.state === "failed";
  if (!sync || (!failed && !isBehind(sync))) return false;
  useStore.getState().askOlderCopy({ instance, offline, sync });
  return true;
}

/** Raise the dialog if this launch left an offer behind, and say whether it did. */
async function offlinePlayOffered(
  instance: Instance,
  reason: string,
  anyway: boolean,
): Promise<boolean> {
  let username: string | null = null;
  try {
    username = await api.takeOfflinePlayOffer(instance.id);
  } catch {
    // Nothing to add: the launch failure below is the news.
    return false;
  }
  if (!username) return false;
  useStore.getState().offerOfflinePlay({
    instanceId: instance.id,
    instanceName: instance.name,
    username,
    reason,
    anyway,
  });
  return true;
}

export async function stopInstance(instance: Instance) {
  const { reportError, refreshInstances } = useStore.getState();
  try {
    await api.stopInstance(instance.id);
    await refreshInstances();
  } catch (e) {
    reportError("Could not stop the game", e);
  }
}

export async function duplicateInstance(instance: Instance) {
  const { reportError, refreshInstances, toast, navigate } = useStore.getState();
  try {
    const copy = await api.duplicateInstance(instance.id, `${instance.name} copy`);
    await refreshInstances();
    toast({ kind: "success", title: `Created ${copy.name}` });
    navigate({ view: "instance", id: copy.id });
  } catch (e) {
    reportError("Could not duplicate", e);
  }
}

export async function openFolder(view: "instance" | "server", id: string) {
  try {
    await revealItemInDir(
      await (view === "instance" ? api.instanceFolder(id) : api.serverFolder(id)),
    );
  } catch (e) {
    useStore.getState().reportError("Could not open the folder", e);
  }
}

// Starting takes out of Mods what only players' games run, and the admin may
// have pressed Start from any screen, not only the console that also says so.
export function sayMoved(moved: string[]) {
  if (moved.length === 0) return;
  useStore.getState().toast({
    kind: "info",
    title:
      moved.length === 1
        ? `Moved ${moved[0]} to Client mods`
        : `Moved ${moved.length} mods to Client mods`,
    body:
      moved.length === 1
        ? "It only runs in players' games, so this server keeps it for players and never loads it."
        : `${moved.join(", ")} only run in players' games, so this server keeps them for players and never loads them.`,
  });
}

/** Start or stop a server from outside its own screen. */
export async function toggleServer(server: Server) {
  const { navigate, refreshServers, reportError } = useStore.getState();
  if (!server.running) navigate({ view: "server", id: server.id });
  // The EULA is a question rather than a step, and its Start button asks it.
  if (!server.running && server.needsEula && !server.eulaAccepted) return;
  try {
    if (server.running) await api.stopServer(server.id);
    else sayMoved((await api.startServer(server.id)).moved);
    await refreshServers();
  } catch (e) {
    reportError(`Could not ${server.running ? "stop" : "start"} ${server.name}`, e);
  }
}
