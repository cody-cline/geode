import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import type { ReactNode } from "react";
import clsx from "clsx";
import {
  ArrowLeft,
  ArrowRightLeft,
  Copy,
  ExternalLink,
  FolderOpen,
  Loader2,
  PackageOpen,
  Pencil,
  Play,
  Settings,
  Share2,
  Square,
  SquareArrowOutUpRight,
  Trash2,
  UserRound,
} from "lucide-react";

import AccountsModal from "./AccountsModal";
import DeleteInstanceModal from "./DeleteInstanceModal";
import DeleteServerModal from "./DeleteServerModal";
import ExportModal from "./ExportModal";
import RenameModal from "./RenameModal";
import StopGameModal from "./StopGameModal";
import TransferServerModal from "./TransferServerModal";
import { duplicateInstance, launchInstance, openFolder, toggleServer } from "../lib/actions";
import { HELD_SAYS, RESTORING_SAYS, instanceHeld, serverRestoring } from "../lib/held";
import { ROWS, itemsFrom } from "../lib/rowMenu";
import type { MenuItem } from "../lib/rowMenu";
import { useStore } from "../lib/store";
import { playedElsewhere } from "../lib/sync";
import type { Instance, Server } from "../lib/types";
import { useBackHandler } from "../lib/useBackHandler";

import styles from "./ContextMenu.module.css";

type Entry = "rule" | (MenuItem & { icon?: ReactNode });

/** The questions the menu can raise that belong to no screen. */
type Asking =
  | { kind: "accounts" }
  | { kind: "stop" | "export" | "delete" | "rename"; view: "instance"; thing: Instance }
  | { kind: "delete" | "rename" | "move"; view: "server"; thing: Server };

const EDGE = 8;

function copy(text: string, title: string) {
  const { toast, reportError } = useStore.getState();
  navigator.clipboard.writeText(text).then(
    () => toast({ kind: "success", title }),
    (e) => reportError("Could not copy that", e),
  );
}

/**
 * Open one of a thing's tabs, by pressing the tab. The route alone does nothing
 * when it already names the one somebody has since left by hand.
 */
function openTab(view: "instance" | "server", id: string, tab: string) {
  const { navigate, backHandlers, goBack } = useStore.getState();
  // Browsing for mods takes the place of the tabs until it is gone back from.
  if (backHandlers.length > 0) goBack();
  navigate({ view, id });
  requestAnimationFrame(() => document.getElementById(`${view}-tab-${tab}`)?.click());
}

function instanceItems(instance: Instance, ask: (a: Asking) => void): Entry[] {
  const { accounts, progress, route, navigate, sync } = useStore.getState();
  const { id, running } = instance;
  const about = { view: "instance", thing: instance } as const;
  const held = instanceHeld(progress, id);
  const elsewhere = playedElsewhere(sync.instances[id]);
  const preparing = Boolean(progress[`launch:${id}`]);
  const play: Entry = running
    ? {
        label: "Stop…",
        icon: <Square size={14} />,
        danger: true,
        run: () => ask({ kind: "stop", ...about }),
      }
    : accounts.length === 0
      ? { label: "Sign in to play…", icon: <UserRound size={14} />, run: () => ask({ kind: "accounts" }) }
      : {
          label: "Play",
          icon: preparing ? <Loader2 size={14} className="spin" /> : <Play size={14} />,
          run: () => void launchInstance(instance),
          disabled: preparing || held || elsewhere !== undefined,
          note: held ? HELD_SAYS : preparing ? "Preparing" : elsewhere,
        };
  const off = running ? { disabled: true, note: "Stop the game first" } : {};
  const here = route.view === "instance" && route.id === id;
  return [
    play,
    ...(here ? [] : [{ label: "Open", icon: <SquareArrowOutUpRight size={14} />, run: () => navigate({ view: "instance", id }) }]),
    "rule",
    { label: "Rename…", icon: <Pencil size={14} />, run: () => ask({ kind: "rename", ...about }) },
    { label: "Open folder", icon: <FolderOpen size={14} />, run: () => void openFolder("instance", id) },
    { label: "Duplicate", icon: <Copy size={14} />, ...off, run: () => void duplicateInstance(instance) },
    { label: "Export…", icon: <PackageOpen size={14} />, run: () => ask({ kind: "export", ...about }) },
    { label: "Settings", icon: <Settings size={14} />, run: () => openTab("instance", id, "settings") },
    "rule",
    { label: "Delete…", icon: <Trash2 size={14} />, danger: true, ...off, run: () => ask({ kind: "delete", ...about }) },
  ];
}

function serverItems(server: Server, ask: (a: Asking) => void): Entry[] {
  const { progress, route, navigate, hosts } = useStore.getState();
  const { id, running } = server;
  const about = { view: "server", thing: server } as const;
  const restoring = serverRestoring(progress, id);
  const starting = Boolean(progress[`server:${id}`] ?? progress[`server-install:${id}`]);
  const here = route.view === "server" && route.id === id;
  return [
    running
      ? { label: "Stop", icon: <Square size={14} />, danger: true, run: () => void toggleServer(server) }
      : {
          label: "Start",
          icon: starting ? <Loader2 size={14} className="spin" /> : <Play size={14} />,
          disabled: starting || restoring || !server.installed,
          note: restoring
            ? RESTORING_SAYS
            : starting
              ? "Starting"
              : server.installed
                ? undefined
                : "This server has no software installed yet",
          run: () => void toggleServer(server),
        },
    ...(here ? [] : [{ label: "Open", icon: <SquareArrowOutUpRight size={14} />, run: () => navigate({ view: "server", id }) }]),
    "rule",
    { label: "Rename…", icon: <Pencil size={14} />, run: () => ask({ kind: "rename", ...about }) },
    ...(server.host
      ? []
      : [{ label: "Open folder", icon: <FolderOpen size={14} />, run: () => void openFolder("server", id) }]),
    ...(hosts.length > 0
      ? [
          {
            label: server.host ? "Move to this computer…" : "Move to another computer…",
            icon: <ArrowRightLeft size={14} />,
            disabled: running,
            note: running ? "Stop the server first" : undefined,
            run: () => ask({ kind: "move", ...about }),
          },
        ]
      : []),
    ...(server.hasWorld
      ? [{ label: "Sharing", icon: <Share2 size={14} />, run: () => openTab("server", id, "share") }]
      : []),
    { label: "Settings", icon: <Settings size={14} />, run: () => openTab("server", id, "settings") },
    "rule",
    {
      label: "Delete…",
      icon: <Trash2 size={14} />,
      danger: true,
      disabled: running,
      note: running ? "Stop it first" : undefined,
      run: () => ask({ kind: "delete", ...about }),
    },
  ];
}

function thingItems(view: string, id: string, ask: (a: Asking) => void): Entry[] {
  const { instances, servers } = useStore.getState();
  const instance = view === "instance" && instances.find((i) => i.id === id);
  const server = view === "server" && servers.find((s) => s.id === id);
  return instance ? instanceItems(instance, ask) : server ? serverItems(server, ask) : [];
}

/**
 * What is under the pointer, from the closest thing to the furthest: the words
 * somebody selected, a link, a line of a log, an instance or a server, a row of
 * a list, and in the end the screen, whose menu is the buttons it leads with.
 */
function itemsAt(target: Element, ask: (a: Asking) => void): Entry[] {
  const chosen = window.getSelection();
  if (chosen?.toString().trim() && chosen.containsNode(target, true)) {
    const text = chosen.toString();
    return [{ label: "Copy", icon: <Copy size={14} />, run: () => copy(text, "Copied") }];
  }

  const link = target.closest<HTMLAnchorElement>("a[href]");
  if (link) {
    return [
      { label: "Open link", icon: <ExternalLink size={14} />, run: () => link.click() },
      { label: "Copy link", icon: <Copy size={14} />, run: () => copy(link.href, "Link copied") },
    ];
  }

  const lines = target.closest<HTMLElement>("[data-lines]");
  const line = target.closest<HTMLElement>("[data-lines] > div");
  if (lines && line) {
    return [
      { label: "Copy this line", icon: <Copy size={14} />, run: () => copy(line.innerText, "Line copied") },
      { label: "Copy everything", icon: <Copy size={14} />, run: () => copy(lines.innerText, "Copied") },
    ];
  }

  const [view, id] = target.closest<HTMLElement>("[data-thing]")?.dataset.thing?.split(":") ?? [];
  if (view && id) return thingItems(view, id, ask);

  const row = target.closest<HTMLElement>(ROWS);
  const own = row ? itemsFrom(row.querySelectorAll("button")) : [];
  if (row?.dataset.copy) {
    own.push({ label: "Copy the text", drawn: null, run: () => copy(row.dataset.copy!, "Copied") });
  }
  if (own.length > 0) return own;

  // A dialog is a mode, and the screen behind it is not on offer.
  const region = target.closest('[role="dialog"], main, aside');
  if (!region || region.getAttribute("role") === "dialog") return [];
  const { route, history, backHandlers, goBack } = useStore.getState();
  const offers: Entry[] = itemsFrom(region.querySelectorAll<HTMLButtonElement>("button[data-offer]"));
  if (region.tagName === "ASIDE") return offers;
  const about = "id" in route ? thingItems(route.view, route.id, ask) : [];
  if (about.length > 0 && offers.length > 0) offers.push("rule");
  const back: Entry[] =
    history.length > 0 || backHandlers.length > 0
      ? [{ label: "Back", icon: <ArrowLeft size={14} />, run: goBack }]
      : [];
  if (back.length > 0 && offers.length + about.length > 0) back.push("rule");
  return [...back, ...offers, ...about];
}

/**
 * The right-click menu, for every screen at once.
 *
 * One listener on the window rather than a handler on each list, because the
 * webview has a menu of its own (Reload, Back, Save image as) and shows it
 * wherever nobody answered. A field keeps that one: Cut, Copy and Paste are in
 * it, and a page is not allowed to paste by itself.
 */
export default function ContextMenu() {
  const [open, setOpen] = useState<{ x: number; y: number; items: Entry[] } | null>(null);
  const [asking, setAsking] = useState<Asking | null>(null);
  const [at, setAt] = useState({ left: 0, top: 0 });
  const menu = useRef<HTMLDivElement>(null);
  /** What had the keyboard, and gets it back. */
  const from = useRef<Element | null>(null);

  const close = useCallback(() => {
    // Before anything opens, for the reason `ShareMenu` gives: a dialog gives
    // the keyboard back to whatever had it when the dialog came up.
    if (menu.current?.contains(document.activeElement)) {
      (from.current as HTMLElement | null)?.focus?.();
    }
    setOpen(null);
  }, []);

  // An overlay, so a shortcut does not change the screen under it and the
  // mouse's back button closes it.
  useBackHandler(open !== null, close, "overlay");

  useEffect(() => {
    // The menu key is about what has the keyboard, but the webview places its
    // event at that thing's lower edge and says it is about whatever is there.
    // It does not always tell the page about the key, so what gives it away is
    // that no mouse button went down for it. A Mac's is Ctrl and a click.
    let pressed = false;
    const onMouse = (e: MouseEvent) => {
      pressed = e.button === 2 || e.ctrlKey;
    };
    function onContextMenu(e: MouseEvent) {
      const byKey = !pressed;
      pressed = false;
      const target = byKey ? document.activeElement : e.target;
      if (!(target instanceof Element) || e.defaultPrevented) return;
      if (target.closest("input, textarea, [contenteditable]")) return setOpen(null);
      e.preventDefault();
      if (menu.current?.contains(target)) return;
      const items = itemsAt(target, setAsking);
      if (items.length === 0) return setOpen(null);
      if (!menu.current) from.current = document.activeElement;
      const box = target.getBoundingClientRect();
      setOpen({
        x: byKey ? box.left + 12 : e.clientX,
        y: byKey ? box.top + 12 : e.clientY,
        items,
      });
    }
    window.addEventListener("mousedown", onMouse, true);
    window.addEventListener("contextmenu", onContextMenu);
    return () => {
      window.removeEventListener("mousedown", onMouse, true);
      window.removeEventListener("contextmenu", onContextMenu);
    };
  }, []);

  // Before the browser paints, so it is never seen half outside the window.
  useLayoutEffect(() => {
    const box = menu.current?.getBoundingClientRect();
    if (!open || !box) return;
    const fit = (want: number, size: number, room: number) =>
      Math.max(EDGE, want + size > room - EDGE ? Math.min(want, room - EDGE - size) : want);
    setAt({
      left: fit(open.x, box.width, window.innerWidth),
      top: fit(open.y, box.height, window.innerHeight),
    });
    menu.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      if (!(e.target instanceof Node && menu.current?.contains(e.target))) close();
    };
    // Captured, so a dialog underneath does not close on the same Escape.
    const keys = (e: KeyboardEvent) => {
      if (e.key === "Escape" || e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        close();
        return;
      }
      const step = { ArrowDown: 1, ArrowUp: -1, Home: 0, End: 0 }[e.key];
      if (step === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      const list = Array.from(
        menu.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [],
      );
      const now = list.indexOf(document.activeElement as HTMLButtonElement);
      const to =
        e.key === "Home" ? 0 : e.key === "End" ? list.length - 1 : now < 0 && step < 0 ? list.length - 1 : now + step;
      list[(to + list.length) % list.length]?.focus();
    };
    document.addEventListener("mousedown", away, true);
    document.addEventListener("scroll", away, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    window.addEventListener("keydown", keys, true);
    return () => {
      document.removeEventListener("mousedown", away, true);
      document.removeEventListener("scroll", away, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("keydown", keys, true);
    };
  }, [open, close]);

  const done = () => setAsking(null);

  return (
    <>
      {open &&
        createPortal(
          <div
            ref={menu}
            className={styles.menu}
            style={{ left: at.left, top: at.top }}
            role="menu"
            aria-label="Actions"
            tabIndex={-1}
          >
            {open.items.map((item, i) =>
              item === "rule" ? (
                <div key={i} className={styles.rule} role="separator" />
              ) : (
                <button
                  key={i}
                  className={clsx(styles.item, item.danger && !item.disabled && styles.danger)}
                  role="menuitem"
                  disabled={item.disabled}
                  title={item.note}
                  onClick={() => {
                    // Gone before it acts: while it is up it is the thing that
                    // Back would close.
                    flushSync(close);
                    item.run();
                  }}
                >
                  {/* A copy of the picture on the row's own button. */}
                  <span
                    className={styles.icon}
                    ref={(el) => {
                      if (el && item.drawn) el.replaceChildren(item.drawn.cloneNode(true));
                    }}
                  >
                    {item.icon}
                  </span>
                  <span>{item.label}</span>
                </button>
              ),
            )}
          </div>,
          document.body,
        )}

      {asking?.kind === "accounts" && <AccountsModal onClose={done} />}
      {asking?.kind === "stop" && <StopGameModal instance={asking.thing} onClose={done} />}
      {asking?.kind === "export" && <ExportModal instance={asking.thing} onClose={done} />}
      {asking?.kind === "rename" && (
        <RenameModal view={asking.view} thing={asking.thing} onClose={done} />
      )}
      {asking?.kind === "move" && (
        <TransferServerModal
          direction={asking.thing.host ? "pull" : "push"}
          server={asking.thing}
          onClose={done}
        />
      )}
      {asking?.kind === "delete" &&
        (asking.view === "instance" ? (
          <DeleteInstanceModal instance={asking.thing} onClose={done} />
        ) : (
          <DeleteServerModal server={asking.thing} onClose={done} />
        ))}
    </>
  );
}
