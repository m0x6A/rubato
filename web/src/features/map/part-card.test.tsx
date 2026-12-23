import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { issue, overview } from "../../../test/fixtures.ts";
import type { IssueSummary, SessionState, SessionStatus } from "../../protocol.ts";
import { buildGraph } from "./graph.ts";
import { PartCard } from "./PartCard.tsx";

// Issue #81, design §6: a part at work breathes; a part at rest is quiet.

const ref = (n: number) => ({ repo: "m0x6A/rubato", number: n });
function session(n: number, status: SessionStatus): SessionState {
  return { companion_id: "c1", user: "m0x6A", cwd: `/w/${n}`, issue: ref(n), source: "hook", status, last_seen: new Date().toISOString() };
}
function withSession(n: number, status: SessionStatus, extra: Partial<IssueSummary> = {}): IssueSummary {
  return issue(n, "rubato-server", { sessions: [session(n, status)], ...extra });
}
function card(issues: IssueSummary[]) {
  const node = buildGraph(overview({ issues })).nodes.find((n) => n.id === "rubato-server");
  if (!node) throw new Error("no rubato-server part");
  render(<PartCard node={node} selected={false} />);
  return screen.getByTestId("node-rubato-server");
}

describe("a part at work and at rest (issue #81)", () => {
  it("breathes only while a session on it is working", () => {
    expect(card([withSession(1, "working")])).toHaveClass("work");
  });

  for (const status of ["unknown", "idle", "blocked", "ended"] as const) {
    it(`does not breathe for a session that is ${status}: unknown never looks like working`, () => {
      expect(card([withSession(1, status)])).not.toHaveClass("work");
    });
  }

  it("says its kind, who works on it, and nothing else when nothing calls for a person (issue #390)", () => {
    const c = card([withSession(1, "working"), withSession(2, "idle"), issue(3, "rubato-server")]);
    expect(c.querySelector(".node-line")).toHaveTextContent(/^context1 working 3 issues pinned here\.$/);
    // The count of issues is for a screen reader; sighted, it is in the inspector.
    expect(c.querySelector(".node-line > .sr-only")).toHaveTextContent("3 issues pinned here.");
    expect(c.querySelector(".badge")).toBeNull();
    expect(c.querySelector("svg.kind-glyph")).not.toBeNull();
  });

  it("has one warning mark, with how many things need a person and which", () => {
    const progress = (n: number) => ({ issue: ref(n), state: "blocked" as const, reason: "spend cap", last_seen: new Date().toISOString() });
    card([issue(1, "rubato-server", { progress: progress(1) }), issue(2, "rubato-server", { progress: progress(2) })]);
    const mark = screen.getByTestId("warnings-rubato-server");
    expect(mark).toHaveTextContent("⚠ 2");
    expect(mark).toHaveTextContent("2 things to look at");
    expect(mark.title.split("\n")).toEqual(["m0x6A/rubato#1 is blocked: spend cap", "m0x6A/rubato#2 is blocked: spend cap"]);
  });
});
