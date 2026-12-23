import { marked } from "marked";

/**
 * Turn a provider's description into safe HTML.
 *
 * The two platforms disagree on format: Modrinth stores Markdown, CurseForge
 * stores HTML. Guessing by content is unreliable (Markdown may contain inline
 * HTML), but Markdown is a superset in practice — `marked` passes HTML through
 * untouched — so everything goes through it, then through the sanitiser.
 */
export function renderProviderBody(raw: string): string {
  let html: string;
  try {
    html = marked.parse(raw, { async: false, gfm: true, breaks: false });
  } catch {
    // A malformed description should degrade to plain text, not an empty pane.
    html = escapeHtml(raw);
  }
  return sanitize(html);
}

function escapeHtml(s: string): string {
  const div = document.createElement("div");
  div.textContent = s;
  return div.innerHTML;
}

/**
 * Elements that never survive a provider's markup, whatever they hold.
 *
 * The last four are not dangerous by name, and each one was a way past the
 * rest of this file:
 *
 * - `svg` and `math` parse by different rules from the HTML around them. SMIL
 *   inside an SVG sets a URL from an attribute nobody thinks to look at
 *   (`<animate attributeName="href" values="javascript:…">`), and an SVG `<a>`
 *   is not the `A` that gets `target="_blank"` below, so clicking one took
 *   this window itself to the author's page.
 * - `noscript` parses one way here, where scripting is off, and another way
 *   when the result is put in the document, where it is on. Markup hidden in a
 *   comment inside one came back as real elements after `sanitize` had
 *   finished with it.
 * - `<dialog open>` is laid out by the browser against the nearest positioned
 *   ancestor, which is the backdrop over the whole window.
 *
 * None of the four turned up in 150 real descriptions from the two platforms.
 */
export const DROPPED_ELEMENTS =
  "script, style, iframe, object, embed, form, link, meta, base, " +
  "svg, math, noscript, dialog";

/**
 * The attributes a description may keep: where a link goes, which picture is
 * shown, and the plain-HTML layout these descriptions are written in.
 * `checked` and `disabled` are a Markdown task list: without them every item
 * reads as not done, and its box can be ticked.
 *
 * An allowlist, because the denylist this replaced named `on*` and `style` and
 * a mod description could still draw over the whole window without either.
 * `class` borrows this app's own stylesheet, whose `position: fixed` classes
 * have the same names in every copy of a release. `popover` puts an element
 * above everything else in the window. `name="createElement"` on an image
 * replaces `document.createElement`, and then React cannot draw at all.
 */
const KEPT_ATTRIBUTES = new Set([
  "href",
  "src",
  "alt",
  "title",
  "width",
  "height",
  "align",
  "valign",
  "colspan",
  "rowspan",
  "start",
  "type",
  "value",
  "checked",
  "disabled",
  "open",
  "color",
  "size",
  "dir",
  "lang",
]);

/** Whether an attribute goes on its name alone, whatever its value says. */
export function attributeDropped(name: string): boolean {
  return !KEPT_ATTRIBUTES.has(name.toLowerCase());
}

/**
 * Where a link really goes, for the ones CurseForge has wrapped.
 *
 * CurseForge rewrites every link out of a description to its own redirect
 * page, `/linkout?remoteUrl=…`, with the address percent-encoded twice. That
 * is relative to their site, so here it resolves to nothing and `urlAllowed`
 * refuses it — which left nearly every link in a CurseForge description
 * underlined and dead. The address inside is what the author wrote, and it is
 * judged by `urlAllowed` like any other.
 */
export function linkTarget(href: string): string {
  const wrapped = /^\/linkout\?remoteUrl=([^&#]+)/i.exec(href);
  if (!wrapped) return href;
  try {
    return decodeURIComponent(decodeURIComponent(wrapped[1]));
  } catch {
    return href;
  }
}

/**
 * Whether a URL out of provider markup may stay: an allowlist over the
 * *resolved* URL, not a denylist over the text.
 *
 * The text and the URL are not the same thing, and the gap is wide enough to
 * walk through. The URL parser strips every TAB, LF and CR from a scheme and
 * every leading C0 control, while nothing trims the middle of a string — so an
 * attribute written `java&#9;script:alert(1)` arrives here as
 * `java\tscript:alert(1)`, which no `startsWith("javascript:")` test catches
 * and which the parser then reads back as `javascript:`. Asking the same
 * parser what the scheme turned out to be closes that, and closes
 * `data:application/xhtml+xml`, `vbscript:` and whatever is next along with
 * it, instead of a list of names that grows one incident at a time.
 *
 * `base` is the document's own base URL, so a relative or `#fragment` URL is
 * judged by what it resolved to: this window's own origin, which is
 * `tauri://localhost` in a packaged build on Linux and so refused, and
 * `http://tauri.localhost` on Windows and so kept. Nothing dangerous can come
 * out of that either way, and a relative URL in a provider's description was
 * written against the provider's site and points at nothing here — so when the
 * attribute goes, the text stays, which is the right end for it.
 */
export function urlAllowed(value: string, base: string): boolean {
  let url: URL;
  try {
    url = new URL(value, base);
  } catch {
    // Not a URL at all, so there is nothing to keep and nothing lost.
    return false;
  }
  return url.protocol === "http:" || url.protocol === "https:" || url.protocol === "mailto:";
}

/**
 * Strip provider-supplied markup down to what this app is willing to render.
 *
 * This is HTML written by third-party authors, so it is treated as untrusted:
 * parse it detached from the document, drop every `DROPPED_ELEMENTS` element,
 * every attribute not in `KEPT_ATTRIBUTES`, and every URL `urlAllowed`
 * refuses.
 *
 * That is a description of what it does, not a claim that it is enough. It is
 * a hand-written sanitiser over a parser with corners nobody here has mapped,
 * and the thing that actually stops a script running is the window's CSP —
 * `default-src 'self'` with no `script-src`, in `src-tauri/tauri.conf.json`.
 * For a while that backstop was carrying this on its own and the comment here
 * said otherwise; `richtext.test.mjs` now fails if the CSP is relaxed, because
 * relaxing it and trusting this function is the pair of edits that turns a mod
 * description into script in this webview.
 */
export function sanitize(html: string): string {
  const doc = new DOMParser().parseFromString(html, "text/html");

  doc.querySelectorAll(DROPPED_ELEMENTS).forEach((el) => el.remove());

  doc.querySelectorAll("*").forEach((el) => {
    for (const attr of [...el.attributes]) {
      const name = attr.name.toLowerCase();
      if (attributeDropped(name)) {
        el.removeAttribute(attr.name);
      } else if (name === "href" || name === "src") {
        const url = linkTarget(attr.value);
        if (urlAllowed(url, document.baseURI)) el.setAttribute(attr.name, url);
        else el.removeAttribute(attr.name);
      }
    }
    if (el.tagName === "A") {
      el.setAttribute("target", "_blank");
      el.setAttribute("rel", "noreferrer noopener");
    }
  });

  return doc.body.innerHTML;
}
