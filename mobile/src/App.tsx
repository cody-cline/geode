import { useEffect, useState } from "react";
import { onBackButtonPress } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import ErrorBoundary from "../../src/components/ErrorBoundary";
import Toasts from "../../src/components/Toasts";
import { useBackHandler } from "../../src/lib/useBackHandler";
import { useStore } from "../../src/lib/store";
import { AddComputer } from "../../src/manage/AddComputer";
import { Computers } from "../../src/manage/Computers";
import { ManagedServer } from "../../src/manage/ManagedServer";
import Scanner from "./Scanner";

type Screen =
  | { at: "computers" }
  | { at: "add"; link?: string }
  | { at: "server"; computerId: string; serverId: string };

const HOME: Screen = { at: "computers" };

/** What Android calls this phone, which the browser in it says of itself. */
const model = /Android [^;]*; ([^;)]+?)(?: Build|[;)])/.exec(navigator.userAgent)?.[1];

export default function App() {
  const [screen, setScreen] = useState<Screen>(HOME);
  const home = () => setScreen(HOME);
  useBackHandler(screen !== HOME, home);

  // Android's back button closes what is open on top, as `goBack` does in the
  // desktop app. It is only taken while there is something to close, and is
  // Android's own the rest of the time, which leaves the app.
  const open = useStore((s) => s.backHandlers.length > 0);
  useEffect(() => {
    if (!open) return;
    const taken = onBackButtonPress(() => useStore.getState().goBack());
    return () => void taken.then((it) => it.unregister());
  }, [open]);

  // A link opened from the phone's own camera: the one that started the app,
  // and one that comes while it is open.
  useEffect(() => {
    const go = (links: (string | null)[] | null) => {
      if (links?.[0]) setScreen({ at: "add", link: links[0] });
    };
    void invoke<string[] | null>("plugin:deep-link|get_current").then(go, () => {});
    const listening = listen<(string | null)[]>("deep-link://new-url", (e) => go(e.payload));
    return () => void listening.then((stop) => stop());
  }, []);

  return (
    <main style={{ height: "100%" }}>
      <ErrorBoundary key={screen.at} whole>
        {screen.at === "add" ? (
          <AddComputer
            link={screen.link}
            suggestedName={model ?? "Phone"}
            onAdded={home}
            onCancel={home}
            scan={(found, close) => <Scanner onFound={found} onClose={close} />}
          />
        ) : screen.at === "server" ? (
          <ManagedServer
            computerId={screen.computerId}
            serverId={screen.serverId}
            onBack={home}
          />
        ) : (
          <Computers
            onOpen={(computerId, serverId) => setScreen({ at: "server", computerId, serverId })}
            onAdd={() => setScreen({ at: "add" })}
          />
        )}
      </ErrorBoundary>
      <Toasts />
    </main>
  );
}
