/**
 * Which view the page shows, read from the URL fragment (issue #357).
 *
 * The fragment names the view (`#/issues/m0x6A/rubato/357`), and the map selection rides inside
 * it as `?sel=part:<id>`, because a part can stay selected while an issue is open. The tenant and
 * the workspace stay in the query (`shared/workspace.ts`). The fragment, not the path: the server
 * answers an unknown path with the page and status 404.
 *
 * A change of view is a new history entry; a change of only the selection replaces the entry.
 * The way up from a view (`parentOf`) is where Escape and a back link go: never `history.back()`,
 * since a pasted link has no history.
 */
import { useSyncExternalStore } from "react";
import type { IssueRef, MapRef } from "../protocol.ts";

/** Which issues the list shows: open ones Rubato tracks, open ones nobody pinned, the finished, or the goals they serve (ADR 0093). */
export type IssueList = "open" | "not-pinned" | "done" | "goals";

/** The parts of an issue's view, one at a time; the overview is the issue's own address. */
export type IssueSection = "overview" | "description" | "plan" | "room" | "sessions" | "pr";

/** Which plans the board shows: those of open issues, or the finished ones. Also where a plan was opened from. */
export type PlanList = "plans" | "plans-done";

/** Where an issue was opened from, when not from the issue list: then that is its way up. */
export type IssueFrom = PlanList | "status" | "needs-you";

export type View =
  | { view: "issues"; list: IssueList }
  /** The inspector of the part or seam selected on the map. */
  | { view: "map" }
  /** What the observed system and the map disagree about, to settle one by one. */
  | { view: "territory" }
  /** The shared draft of the map: edit mode. */
  | { view: "draft" }
  /** `from`: the board the issue was opened from, which is then its way up. */
  | { view: "issue"; issue: IssueRef; section: IssueSection; from: IssueFrom | null }
  | { view: "new-issue"; at: MapRef | null }
  | { view: "plans"; list: PlanList }
  | { view: "companions" }
  /** Pairing a machine: done once, so not part of the lanes. */
  | { view: "pair" }
  | { view: "repos" }
  /** One repository the map names: `owner/name`. */
  | { view: "repo"; repo: string }
  /** The agent's design review of an issue's plan, a page of its own (issue #380); its way up is the plan. */
  | { view: "review"; issue: IssueRef }
  /** A page of its own. `from`: opened from the Status page, which is then its way up; else its repo is. */
  | { view: "pull"; repo: string; number: number; from: "status" | null }
  /** Every open issue with its pull requests and the workflow step each is on, a page of its own (issues #373, #378). */
  | { view: "status" }
  /** What waits for the person looking, a page of its own (ADR 0093). */
  | { view: "needs-you" }
  | { view: "findings" }
  | { view: "settings" }
  | { view: "workspaces" }
  | { view: "members" }
  | { view: "operator" }
  | { view: "not-found"; fragment: string };

/** A view, and the part or seam selected on the map beside it. */
export type Route = View & { sel: MapRef | null };

export const HOME: Route = { view: "issues", list: "open", sel: null };

const ID = /^[A-Za-z0-9._-]+$/;

/** The lists of the issue view that have a path of their own; the open list is `/issues`. */
const LISTS: Record<string, IssueList> = { "not-pinned": "not-pinned", done: "done", goals: "goals" };

/** The names a board goes by in `?from=`. */
/** The path of the board's finished plans: `/plans/done`. */
const BOARD_DONE = "done";
const BOARDS: Record<string, IssueFrom> = { plans: "plans", "plans-done": "plans-done", status: "status", "needs-you": "needs-you" };

/** The sections of an issue's view that have a path of their own. */
const SECTIONS: Record<string, IssueSection> = { description: "description", plan: "plan", room: "room", sessions: "sessions", pr: "pr" };

function parseRef(s: string | null): MapRef | null {
  if (!s) {
    return null;
  }
  const colon = s.indexOf(":");
  const kind = s.slice(0, colon);
  const id = s.slice(colon + 1);
  if ((kind !== "part" && kind !== "seam") || !ID.test(id)) {
    return null;
  }
  return { kind: kind === "part" ? "node" : "seam", id };
}

function formatRef(ref: MapRef): string {
  return `${ref.kind === "seam" ? "seam" : "part"}:${ref.id}`;
}

function parseIssue(owner: string | undefined, repo: string | undefined, n: string | undefined): IssueRef | null {
  if (!owner || !repo || !n || !ID.test(owner) || !ID.test(repo) || !/^[1-9][0-9]*$/.test(n)) {
    return null;
  }
  return { repo: `${owner}/${repo}`, number: Number(n) };
}

/** The route a fragment names. An empty one is the issue list; one that names nothing is `not-found`. */
export function parseRoute(hash: string): Route {
  const fragment = hash.startsWith("#") ? hash.slice(1) : hash;
  if (fragment === "" || fragment === "/") {
    return HOME;
  }
  const q = fragment.indexOf("?");
  const path = q < 0 ? fragment : fragment.slice(0, q);
  const params = new URLSearchParams(q < 0 ? "" : fragment.slice(q + 1));
  const sel = parseRef(params.get("sel"));
  const notFound: Route = { view: "not-found", fragment, sel: null };
  if (!path.startsWith("/")) {
    return notFound;
  }
  let parts: string[];
  try {
    parts = path.slice(1).split("/").map(decodeURIComponent);
  } catch {
    return notFound;
  }
  const [head, a, b, c, d, ...rest] = parts;
  if (rest.length > 0) {
    return notFound;
  }
  const only = a === undefined;
  switch (head) {
    case "issues": {
      if (only) {
        return { view: "issues", list: "open", sel };
      }
      const named = a === undefined ? undefined : LISTS[a];
      if (named && b === undefined) {
        return { view: "issues", list: named, sel };
      }
      if (a === "new" && b === undefined) {
        const at = params.get("at");
        const ref = parseRef(at);
        return at !== null && ref === null ? notFound : { view: "new-issue", at: ref, sel };
      }
      const issue = parseIssue(a, b, c);
      if (issue && d === "review") {
        return params.has("from") ? notFound : { view: "review", issue, sel };
      }
      const section = d === undefined ? "overview" : SECTIONS[d];
      const asked = params.get("from");
      const from = asked === null ? null : BOARDS[asked];
      if (from === undefined) {
        return notFound;
      }
      return issue && section ? { view: "issue", issue, section, from, sel } : notFound;
    }
    case "plans": {
      if (only) {
        return { view: "plans", list: "plans", sel };
      }
      if (a === BOARD_DONE && b === undefined) {
        return { view: "plans", list: "plans-done", sel };
      }
      // An address from before the plan became a part of its issue: the same plan, the board its way up.
      const issue = parseIssue(a, b, c);
      return issue && d === undefined ? { view: "issue", issue, section: "plan", from: "plans", sel } : notFound;
    }
    case "settings":
      if (d !== undefined || c !== undefined) {
        return notFound;
      }
      if (a === "workspaces" && b === undefined) {
        return { view: "workspaces", sel };
      }
      return only ? { view: "settings", sel } : notFound;
    case "repos": {
      if (only) {
        return { view: "repos", sel };
      }
      const repo = parseIssue(a, b, "1");
      return repo && c === undefined ? { view: "repo", repo: repo.repo, sel } : notFound;
    }
    case "pulls": {
      const pull = parseIssue(a, b, c);
      const asked = params.get("from");
      if (asked !== null && asked !== "status") {
        return notFound;
      }
      return pull && d === undefined ? { view: "pull", repo: pull.repo, number: pull.number, from: asked, sel } : notFound;
    }
    case "map":
      if (a === "territory" && b === undefined) {
        return { view: "territory", sel };
      }
      if (a === "draft" && b === undefined) {
        return { view: "draft", sel };
      }
      // The inspector is of something: with nothing selected there is nothing to show.
      return only && sel ? { view: "map", sel } : notFound;
    case "companions":
      if (a === "pair" && b === undefined) {
        return { view: "pair", sel };
      }
      return only ? { view: "companions", sel } : notFound;
    case "findings":
    case "members":
    case "operator":
    case "status":
    case "needs-you":
      return only ? { view: head, sel } : notFound;
    default:
      return notFound;
  }
}

/** The fragment of a route, `#` included. `parseRoute(formatRoute(r))` gives `r` back. */
export function formatRoute(route: Route): string {
  const params = new URLSearchParams();
  let path: string;
  switch (route.view) {
    case "issues":
      path = route.list === "open" ? "/issues" : `/issues/${route.list}`;
      break;
    case "issue":
      path = `/issues/${route.issue.repo}/${route.issue.number}${route.section === "overview" ? "" : `/${route.section}`}`;
      if (route.from) {
        params.set("from", route.from);
      }
      break;
    case "review":
      path = `/issues/${route.issue.repo}/${route.issue.number}/review`;
      break;
    case "new-issue":
      path = "/issues/new";
      if (route.at) {
        params.set("at", formatRef(route.at));
      }
      break;
    case "workspaces":
      path = "/settings/workspaces";
      break;
    case "repo":
      path = `/repos/${route.repo}`;
      break;
    case "pair":
      path = "/companions/pair";
      break;
    case "territory":
      path = "/map/territory";
      break;
    case "draft":
      path = "/map/draft";
      break;
    case "pull":
      path = `/pulls/${route.repo}/${route.number}`;
      if (route.from) {
        params.set("from", route.from);
      }
      break;
    case "plans":
      path = route.list === "plans" ? "/plans" : `/plans/${BOARD_DONE}`;
      break;
    case "not-found":
      return `#${route.fragment}`;
    default:
      path = `/${route.view}`;
  }
  if (route.sel) {
    params.set("sel", formatRef(route.sel));
  }
  // The ids are plain (`ID`), so the colon reads better unescaped.
  const query = params.toString().replaceAll("%3A", ":");
  return `#${path}${query ? `?${query}` : ""}`;
}

/** An issue's pull request: the pull request's page, reached from its issue (issue #382). */
export function isIssuePull(route: Route): boolean {
  return route.view === "issue" && route.section === "pr";
}

/**
 * The views that are a page of their own, with the map and the panel hidden: the settings, the
 * people, the operator's, Status with the pull request's view (issue #378), and the agent's design review (issue #380).
 */
export function isPage(route: Route): boolean {
  return route.view === "settings" || route.view === "workspaces" || route.view === "members" || route.view === "operator" || route.view === "status" || route.view === "needs-you" || route.view === "pull" || route.view === "review" || isIssuePull(route);
}

/**
 * Whether two routes show the same view, whatever is selected on the map. An issue is one view
 * whichever of its sections shows: moving between them is not a step for Back. Its pull request
 * is a page of its own, so going there is one.
 */
export function sameView(a: Route, b: Route): boolean {
  const flat = (r: Route): Route => (r.view === "issue" ? { ...r, section: r.section === "pr" ? "pr" : "overview", from: null, sel: null } : { ...r, sel: null });
  return formatRoute(flat(a)) === formatRoute(flat(b));
}

/**
 * The way up from a route, or null at the top: where Escape and a back link lead. A selection is
 * the last thing to go, so an issue closes before the part it was opened from is deselected.
 */
export function parentOf(route: Route): Route | null {
  switch (route.view) {
    case "issue":
      // The pull request's page closes to its issue.
      if (route.section === "pr") {
        return { ...route, section: "overview" };
      }
      if (route.from === "status" || route.from === "needs-you") {
        return { view: route.from, sel: route.sel };
      }
      if (route.from) {
        return { view: "plans", list: route.from, sel: route.sel };
      }
      // Closed, the part it was opened beside shows again: its inspector.
      return route.sel ? { view: "map", sel: route.sel } : HOME;
    case "review":
      return { view: "issue", issue: route.issue, section: "plan", from: null, sel: route.sel };
    case "new-issue":
      return route.sel ? { view: "map", sel: route.sel } : HOME;
    case "findings":
    case "territory":
    case "draft":
    case "not-found":
      return { view: "issues", list: "open", sel: route.sel };
    case "map":
      return HOME;
    case "repo":
      return { view: "repos", sel: route.sel };
    case "pair":
      return { view: "companions", sel: route.sel };
    case "pull":
      return route.from ? { view: "status", sel: route.sel } : { view: "repo", repo: route.repo, sel: route.sel };
    case "plans":
      if (route.sel) {
        return { ...route, sel: null };
      }
      return route.list === "plans" ? null : { view: "plans", list: "plans", sel: null };
    case "issues":
      if (route.sel) {
        return { ...route, sel: null };
      }
      return route.list === "open" ? null : HOME;
    case "settings":
    case "workspaces":
    case "members":
    case "operator":
      return { view: "issues", list: "open", sel: route.sel };
    default:
      return route.sel ? { ...route, sel: null } : null;
  }
}

const listeners = new Set<() => void>();

function emit(): void {
  for (const l of listeners) {
    l();
  }
}

function subscribe(listener: () => void): () => void {
  if (listeners.size === 0) {
    window.addEventListener("hashchange", emit);
    window.addEventListener("popstate", emit);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      window.removeEventListener("hashchange", emit);
      window.removeEventListener("popstate", emit);
    }
  };
}

/** The route the URL names now. */
export function currentRoute(): Route {
  return parseRoute(location.hash);
}

/**
 * Show another route. A new view is a new history entry; the same view with another selection,
 * or `replace`, takes the place of the current one. Going where the page already is does nothing.
 */
export function navigate(route: Route, opts: { replace?: boolean } = {}): void {
  const hash = formatRoute(route);
  const here = currentRoute();
  if (formatRoute(here) === hash) {
    return;
  }
  const url = location.pathname + location.search + hash;
  if (opts.replace || sameView(here, route)) {
    history.replaceState(history.state, "", url);
  } else {
    history.pushState(null, "", url);
  }
  emit();
}

let cached: { hash: string; route: Route } | null = null;

function snapshot(): Route {
  const hash = location.hash;
  if (cached?.hash !== hash) {
    cached = { hash, route: parseRoute(hash) };
  }
  return cached.route;
}

/**
 * A link to something on the page itself (`<a href="#id">`): scroll to it and focus it, without
 * touching the fragment, which names the view.
 */
export function showOnPage(e: { preventDefault(): void }, id: string): void {
  e.preventDefault();
  const el = document.getElementById(id);
  if (!el) {
    return;
  }
  el.scrollIntoView({ block: "center" });
  if (el instanceof HTMLElement) {
    if (!el.hasAttribute("tabindex")) {
      el.setAttribute("tabindex", "-1");
    }
    el.focus({ preventScroll: true });
  }
}

/** The current route, kept in step with the URL: Back, Forward, a pasted link and `navigate`. */
export function useRoute(): Route {
  return useSyncExternalStore(subscribe, snapshot);
}

const AFTER_LOGIN = "rubato.after-login";

/**
 * The login page is about to send the person to GitHub: remember the address they asked for,
 * with its tenant and workspace, since an issue is an issue of one workspace.
 */
export function keepRouteForLogin(): void {
  try {
    if (location.hash.length > 1) {
      sessionStorage.setItem(AFTER_LOGIN, location.search + location.hash);
    }
  } catch {
    // No storage: the person lands on the issue list after logging in.
  }
}

/**
 * Back from the login, which returns to `/` with no fragment: show the view asked for before it.
 * Called once, before the first render.
 */
export function restoreRouteAfterLogin(): void {
  try {
    const kept = sessionStorage.getItem(AFTER_LOGIN);
    if (kept === null) {
      return;
    }
    sessionStorage.removeItem(AFTER_LOGIN);
    if (location.hash.length <= 1 && location.search === "") {
      history.replaceState(history.state, "", location.pathname + kept);
    }
  } catch {
    // nothing kept
  }
}
