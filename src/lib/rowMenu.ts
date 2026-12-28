/**
 * What a right-click on a row offers, read off the row itself.
 *
 * Every list in this app already draws what can be done to a thing as buttons
 * on its row, with the reasons for not offering one written into them. So the
 * menu is those buttons: it cannot offer something the row does not, it goes
 * grey where the row does, and a button added to a row is in the menu with no
 * further thought. The same argument `pressLaunch` makes for its key.
 *
 * A row that is not a `[data-row]`, an `<li>` or an `<article>` says so with
 * `data-menu`. A button whose words only make sense where it is drawn, like a
 * mod's own name on the button that opens it, says what it does with
 * `data-menu-label`, and an empty one keeps it out of the menu.
 */
export const ROWS = "[data-row], [data-menu], li, article";

export interface MenuItem {
  label: string;
  /** Why it is off, or a word on what it is about to do. */
  note?: string;
  disabled?: boolean;
  danger?: boolean;
  /** An icon to copy off the button this stands for. */
  drawn?: Element | null;
  run: () => void;
}

/** The words on a button, without the key printed beside them. */
function words(node: Node): string {
  if (node.nodeType === 3) return node.textContent ?? "";
  if (/^(kbd|svg)$/i.test(node.nodeName)) return "";
  return Array.from(node.childNodes).map(words).join("");
}

export function labelOf(button: HTMLElement): string {
  return (
    button.dataset.menuLabel ??
    (words(button).replace(/\s+/g, " ").trim() ||
      button.getAttribute("aria-label") ||
      button.title)
  );
}

export function itemsFrom(buttons: Iterable<HTMLButtonElement>): MenuItem[] {
  return Array.from(buttons).flatMap((button) => {
    const label = labelOf(button);
    // Nothing to call it, or not on screen to be pressed.
    if (!label || button.getClientRects().length === 0) return [];
    return {
      label,
      note: button.disabled ? button.title || undefined : undefined,
      disabled: button.disabled,
      danger:
        button.classList.contains("btn-danger") || /^(Delete|Remove)\b/.test(label),
      drawn: button.querySelector("svg"),
      run: () => {
        // Asked again, because the menu may have been open for a while and
        // React reuses an element: what was Start can be Stop by now.
        if (!button.isConnected || button.disabled || labelOf(button) !== label) return;
        button.focus();
        button.click();
      },
    };
  });
}
