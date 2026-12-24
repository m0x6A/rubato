import { useEffect, useRef } from "react";
import type { Need } from "./needs.ts";

const KEY = "rubato.notify";

/** Whether this browser can show a notification here: not over plain http, where browsers refuse. */
export function canNotify(): boolean {
  return typeof Notification !== "undefined" && window.isSecureContext;
}

export function notifyOn(): boolean {
  try {
    return canNotify() && Notification.permission === "granted" && localStorage.getItem(KEY) === "on";
  } catch {
    return false;
  }
}

/** Turn notifications on, asking the browser once, or off. Returns whether they are on now. */
export async function setNotify(on: boolean): Promise<boolean> {
  const granted = on && canNotify() && (await Notification.requestPermission()) === "granted";
  try {
    localStorage.setItem(KEY, granted ? "on" : "off");
  } catch {
    return false;
  }
  return granted;
}

/**
 * What waits for the person, where they look without the page open: the count in the tab's title,
 * and one notification per new thing while the page is hidden, when they turned that on.
 */
export function useTold(needs: Need[], ready: boolean): void {
  const known = useRef<Set<string> | null>(null);
  useEffect(() => {
    document.title = needs.length > 0 ? `(${needs.length}) Rubato` : "Rubato";
  }, [needs.length]);
  useEffect(() => {
    if (!ready) {
      return;
    }
    const before = known.current;
    known.current = new Set(needs.map((n) => n.key));
    // What waited when the page opened is on the page; only what comes after is news.
    if (before === null || !document.hidden || !notifyOn()) {
      return;
    }
    for (const n of needs.filter((x) => !before.has(x.key))) {
      const shown = new Notification(n.about, { body: n.says, tag: n.key });
      shown.onclick = () => {
        window.focus();
        location.hash = "#/needs-you";
        shown.close();
      };
    }
  }, [needs, ready]);
}
