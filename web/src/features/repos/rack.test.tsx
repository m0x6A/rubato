import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ConnectedRepo } from "../../protocol.ts";
import { RackUnit } from "./ConnectedRepos.tsx";

const repo = (name: string, extra: Partial<ConnectedRepo>): ConnectedRepo => ({ repo: name, in_map: true, covered: true, open_issues: 0, plans: 0, sessions: 0, unattributed: 0, ...extra });

describe("a repo in the list (UX review 2026-12-23)", () => {
  it("says what is open in it in words, leaves out what is zero, and names what is missing with its cost", () => {
    render(<RackUnit repo={repo("a/two", { open_issues: 3, plans: 0, sessions: 1, covered: false, unattributed: 1 })} />);
    const unit = screen.getByTestId("repo-a/two");
    expect([...screen.getByTestId("repo-counts-a/two").children].map((c) => c.textContent)).toEqual(["3 open issues", "1 session"]);
    expect(unit).toHaveTextContent("Not covered by the GitHub App: its branches, plans and pull requests cannot be read.");
    expect(unit).toHaveTextContent("1 not tied to an issue");
  });

  it("a connected repo says nothing about being connected, and an idle one says nothing is open", () => {
    render(<RackUnit repo={repo("a/zero", {})} />);
    const unit = screen.getByTestId("repo-a/zero");
    expect(screen.getByTestId("repo-counts-a/zero")).toHaveTextContent("Nothing open.");
    expect(unit).not.toHaveTextContent(/not covered|not in the map/i);
  });
});

describe("what a repo provides, on its rack unit (issue #89)", () => {
  it("lists parts with their descriptions, seams owned and used, and journeys", () => {
    const provides = {
      parts: [{ id: "auth-api", kind: "context" as const, repo: "acme/auth", description: "Issues and checks tokens" }],
      owns: [{ id: "shop-auth", from: "shop-web", to: "auth-api", owner: "auth-api" }],
      uses: [{ id: "auth-db", from: "auth-api", to: "db", owner: "db" }],
      scenarios: [{ id: "buy", name: "Buy something", steps: [] }],
    };
    render(<RackUnit repo={repo("acme/auth", {})} provides={provides} />);
    const unit = screen.getByTestId("provides-acme/auth");
    expect(unit).toHaveTextContent("1 part · owns 1 seam · uses 1 · in 1 journey");
    expect(unit).toHaveTextContent("auth-api — Issues and checks tokens");
    expect(unit).toHaveTextContent("Owns shop-auth");
    expect(unit).toHaveTextContent("Uses auth-db");
    expect(unit).toHaveTextContent("Buy something");
  });

  it("a repo outside the map says so instead of an empty list", () => {
    render(<RackUnit repo={repo("acme/loose", { in_map: false })} provides={{ parts: [], owns: [], uses: [], scenarios: [] }} />);
    expect(screen.getByTestId("provides-acme/loose")).toHaveTextContent("No part of the map lives in this repo.");
  });
});
