import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { legacyKeys, parsePlan } from "../../../actions/plan-check/src/parse-plan.ts";
import { listAdrs, parseAdr } from "../scripts/adrs.ts";
import { HOOK_EVENTS, main, renderHooks, templatePath, renderManualHooks, STAND_DOWN } from "../scripts/hooks.ts";
import { install } from "../scripts/install.ts";
import { normalisePlan, planSha } from "../scripts/lib/plan-sha.ts";
import { render, summarize } from "../scripts/map.ts";
import { check, FRONT_MATTER_KEYS, init, planTemplate, SPEC_HEADINGS } from "../scripts/plan.ts";
import { loadWorkspace, matchedMaps, parseWorkspace, repoForCwd, selectLine, workspaceCandidates, type Workspace } from "../scripts/lib/local.ts";

const root = resolve(import.meta.dirname, "../../..");

function git(cwd: string, ...args: string[]): string {
  return execFileSync("git", ["-C", cwd, ...args], { encoding: "utf8" }).trim();
}

/** A temp "connected repo" with origin set and an issue branch checked out. */
function tempRepo(origin: string, branch: string): string {
  const dir = mkdtempSync(join(tmpdir(), "rubato-skill-"));
  git(dir, "init", "-q", "-b", "main");
  git(dir, "remote", "add", "origin", `https://github.com/${origin}.git`);
  writeFileSync(join(dir, "README.md"), "x\n");
  git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "add", "-A");
  git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init");
  git(dir, "checkout", "-q", "-b", branch);
  return dir;
}

/** A temp map repo with a map that has one repo override, plus two ADRs. */
function tempMapRepo(): { dir: string; ws: Workspace } {
  const dir = mkdtempSync(join(tmpdir(), "rubato-map-"));
  mkdirSync(join(dir, "docs/decisions"), { recursive: true });
  const map = readFileSync(join(root, "docs/design/rubato-map.yml"), "utf8").replace(
    "repos:\n  - name: m0x6A/rubato\n    plan_path: docs/plans/{issue}.md\n",
    "repos:\n  - name: m0x6A/rubato\n    plan_path: docs/plans/{issue}.md\n  - name: acme/pantry\n    plan_path: features/{issue}-{slug}/plan.md\n",
  );
  writeFileSync(join(dir, "system-map.yml"), map);
  writeFileSync(join(dir, "docs/decisions/0001-a.md"), "# 0001. Do a thing\n\n- **Status:** accepted\n- **Seam:** none\n\n## Decision\n\nWe do a thing.\n\n## Alternatives considered\n\n- x\n");
  writeFileSync(join(dir, "docs/decisions/0002-b.md"), "# 0002. Try b\n\n- **Status:** proposed\n- **Seam:** companion-server\n\n## Decision\n\nMaybe b.\n");
  git(dir, "init", "-q", "-b", "main");
  git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "add", "-A");
  git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "map");
  const mapClone = { repo: "acme/map", path: "system-map.yml", local: dir };
  const ws: Workspace = { map: mapClone, maps: [mapClone], repos: [] };
  return { dir, ws };
}

describe("workspace", () => {
  it("looks for local.yml first (RUBATO_LOCAL, XDG, ~/.config), then the old workspace.yml", () => {
    const c = workspaceCandidates({ RUBATO_LOCAL: "/x/l.yml", RUBATO_WORKSPACE: "/x/w.yml", XDG_CONFIG_HOME: "/xdg" });
    expect(c[0]).toBe("/x/l.yml");
    expect(c[1]).toBe("/xdg/rubato/local.yml");
    expect(c[2]).toMatch(/\.config\/rubato\/local\.yml$/);
    expect(c[3]).toBe("/x/w.yml");
    expect(c[4]).toBe("/xdg/rubato/workspace.yml");
    expect(c[5]).toMatch(/\.config\/rubato\/workspace\.yml$/);
  });

  it("reads an old workspace.yml with map: as one map, warning once", () => {
    const dir = mkdtempSync(join(tmpdir(), "local-"));
    writeFileSync(join(dir, "workspace.yml"), "map:\n  repo: a/m\n  path: m.yml\n  local: /m\nrepos: []\n");
    const warned: string[] = [];
    const ws = loadWorkspace({ RUBATO_WORKSPACE: join(dir, "workspace.yml"), HOME: dir }, (s) => warned.push(s));
    expect(ws.maps.map((m) => m.repo)).toEqual(["a/m"]);
    expect(ws.map).toEqual(ws.maps[0]);
    expect(warned.length).toBe(1);
    expect(warned[0]).toMatch(/now local\.yml/);
  });

  it("lists several maps, and a session gets the ones naming its repo", () => {
    const ws = parseWorkspace("maps:\n  - { repo: a/admin-map, path: m.yml, local: /a }\n  - { repo: a/shop-map, path: m.yml, local: /s }\nrepos: []\n", "two");
    const maps: Record<string, { repos?: { name: string }[]; nodes: { repo?: string }[] }> = {
      "/a/m.yml": { repos: [{ name: "acme/auth" }], nodes: [{ repo: "acme/admin" }] },
      "/s/m.yml": { nodes: [{ repo: "acme/auth" }, { repo: "acme/shop" }] },
    };
    const load = (f: string) => maps[f] as (typeof maps)[string];
    expect(matchedMaps(ws, "acme/auth", load).map((m) => m.clone.repo)).toEqual(["a/admin-map", "a/shop-map"]);
    expect(matchedMaps(ws, "ACME/shop", load).map((m) => m.clone.repo)).toEqual(["a/shop-map"]);
    expect(matchedMaps(ws, "acme/other", load)).toEqual([]);
    expect(JSON.parse(selectLine("acme/auth", 2, 2)).outcome).toBe("several");
    expect(JSON.parse(selectLine("acme/other", 0, 2)).outcome).toBe("none");
  });

  it("parses the example and rejects a workspace without a map", () => {
    const ws = parseWorkspace(readFileSync(join(root, "skills/rubato/local.example.yml"), "utf8"), "example");
    expect(ws.map.repo).toBe("m0x6A/rubato");
    expect(ws.otel?.protocol).toBe("http/protobuf");
    expect(() => parseWorkspace("repos: []\n", "bad")).toThrow(/map needs/);
    expect(repoForCwd(ws, "/home/me/develop/rubato/crates")?.name).toBe("m0x6A/rubato");
    expect(repoForCwd(ws, "/home/me/develop/other")).toBeUndefined();
  });
});

describe("map.ts", () => {
  it("summarises a valid map with its version and the repo's plan path", async () => {
    const { dir, ws } = tempMapRepo();
    const repo = tempRepo("acme/pantry", "issue/7-restock");
    const s = await summarize(ws, repo);
    // Live parts only: tmux-ide and its seam are retired (ADR 0070, ADR 0077).
    expect(s.nodes.length).toBe(13);
    expect(s.seams.length).toBe(14);
    expect(s.seams.map((x) => x.id)).toContain("skill-github");
    expect(s.seams.map((x) => x.id)).toContain("server-service-graph");
    expect(s.map_version).toBe(git(dir, "rev-parse", "--short", "HEAD"));
    expect(s.repo).toBe("acme/pantry");
    expect(s.plan_path_template).toBe("features/{issue}-{slug}/plan.md");
    expect(render(s)).toContain("- rubato-companion [context]");
  });

  it("map.ts lists retired ids apart, with counts, never among the ids a plan may name (ADR 0077)", async () => {
    const { ws } = tempMapRepo();
    const repo = tempRepo("acme/pantry", "issue/7-restock");
    const s = await summarize(ws, repo);
    expect(s.retired).toEqual([
      { id: "tmux-ide", what: "node", adr: "0070" },
      { id: "companion-tmux-ide", what: "seam", adr: "0070" },
    ]);
    expect(s.nodes.map((n) => n.id)).not.toContain("tmux-ide");
    expect(s.seams.map((x) => x.id)).not.toContain("companion-tmux-ide");
    const text = render(s);
    expect(text).toContain("13 nodes, 14 seams, 2 retired");
    expect(text).toContain("## Retired (do not use)");
    expect(text).toContain("- tmux-ide (node), retired by ADR 0070");
    expect(text).toContain("- companion-tmux-ide (seam), retired by ADR 0070");
    const nodes = text.slice(text.indexOf("## Nodes"), text.indexOf("## Retired"));
    expect(nodes).not.toMatch(/^- (companion-)?tmux-ide/m);
  });

  it("map.ts lists flows per seam", async () => {
    const { dir, ws } = tempMapRepo();
    writeFileSync(join(dir, "system-map.yml"), readFileSync(join(root, "schema/fixtures/maps/flows.yml"), "utf8"));
    const s = await summarize(ws, dir);
    const seam = s.seams.find((x) => x.id === "web-server");
    expect(seam?.flows).toEqual([
      { kind: "data", from: "server", to: "web", carries: "Overview" },
      { kind: "data", from: "web", to: "server", carries: "PinRequest" },
      { kind: "control", from: "server", to: "web", carries: "WebEvent Changed" },
    ]);
    expect(seam?.description).toBe("The browser reads the whole picture and writes pins.");
    // A seam without flows lists none.
    expect(s.seams.find((x) => x.id === "server-store")?.flows).toBeUndefined();
    const text = render(s);
    expect(text).toContain("  - data: server → web: Overview");
    expect(text).toContain("  - control: server → web: WebEvent Changed");
  });

  it("map.ts lists scenarios with their steps, which are not ids a plan may name", async () => {
    const { dir, ws } = tempMapRepo();
    writeFileSync(join(dir, "system-map.yml"), readFileSync(join(root, "schema/fixtures/maps/scenarios.yml"), "utf8"));
    const s = await summarize(ws, dir);
    expect(s.scenarios.map((x) => `${x.id}:${x.steps.length}`)).toEqual(["pin-an-issue:4", "read-back:1"]);
    const text = render(s);
    expect(text).toContain("## Scenarios (journeys over the flows above; not ids a plan may name)");
    expect(text).toContain("- pin-an-issue: Pin an issue — A person drops an issue on a part and every browser sees it.");
    expect(text).toContain("  3. control: server → web over web-server: WebEvent Changed — every browser is told something changed");
    // A map without scenarios prints no section.
    writeFileSync(join(dir, "system-map.yml"), readFileSync(join(root, "schema/fixtures/maps/flows.yml"), "utf8"));
    expect(render(await summarize(ws, dir))).not.toContain("## Scenarios");
  });

  it("refuses a map that fails the schema", async () => {
    const { dir, ws } = tempMapRepo();
    writeFileSync(join(dir, "system-map.yml"), "version: 1\nname: x\nnodes:\n  - id: a\n    kind: nonsense\n");
    await expect(summarize(ws, dir)).rejects.toThrow(/schema/);
  });
});

describe("adrs.ts", () => {
  it("lists ADRs with status and decision text", () => {
    const { ws } = tempMapRepo();
    const adrs = listAdrs(ws);
    expect(adrs.map((a) => `${a.number}:${a.status}`)).toEqual(["0001:accepted", "0002:proposed"]);
    expect(adrs[0]?.decision).toBe("We do a thing.");
    expect(parseAdr("x.md", "no title here")).toBeNull();
  });
});

describe("plan.ts", () => {
  it("with two maps, a plan fits when it fits either; init leaves out map_version; paths must agree (ADR 0045)", async () => {
    const { dir, ws } = tempMapRepo();
    // A second map for the same repo that also has a part the first lacks.
    const shop = readFileSync(join(dir, "system-map.yml"), "utf8")
      .replace("nodes:\n", "nodes:\n  - id: rubato-orchestrator\n    kind: context\n    repo: m0x6A/rubato\n")
      .replace("  - name: acme/pantry\n    plan_path: features/{issue}-{slug}/plan.md\n", "  - name: acme/pantry\n    plan_path: pantry/{issue}.md\n");
    writeFileSync(join(dir, "shop.yml"), shop);
    const second = { repo: "acme/shop-map", path: "shop.yml", local: dir };
    const two: Workspace = { ...ws, maps: [ws.map, second] };
    const a = tempRepo("m0x6A/rubato", "issue/13-two");
    const path = await init(two, a, { issue: "m0x6A/rubato#13", slug: "two", title: "Two: maps" });
    const text = readFileSync(join(a, path), "utf8");
    expect(text).not.toContain("map_version:");
    expect(text).toContain('title: "Two: maps"');
    const oRowHead = "| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n";
    writeFileSync(join(a, path), text
      .replace("| | affected | | |", "| rubato-orchestrator | affected | orchestrates | companion-server |")
      .replace(`${oRowHead}| | | | | |`, `${oRowHead}| companion-server | server drops it | counter \`rubato.events.dropped\` | Companions | rubato-server |`));
    const r = await check(two, a);
    expect(r.ok, JSON.stringify(r.line)).toBe(true);
    expect(r.line["maps_checked"]).toBe(2);
    expect(r.line["fits"]).toEqual(["acme/shop-map"]);
    // The on-purpose failure: with the first map alone it names an unknown part.
    const one = await check(ws, a);
    expect(one.ok).toBe(false);
    expect(one.line["maps_checked"]).toBeUndefined();
    // The maps disagree on acme/pantry's plan path: refused, not guessed.
    const b = tempRepo("acme/pantry", "issue/7-restock");
    await expect(init(two, b, { issue: "acme/pantry#7", slug: "restock" })).rejects.toThrow(/different plan paths/);
  });

  it("writes the plan at the default path and at a per-repo override, and the result passes the check once filled", async () => {
    const { ws } = tempMapRepo();
    const a = tempRepo("m0x6A/rubato", "issue/12-thing");
    const pathA = await init(ws, a, { issue: "m0x6A/rubato#12", slug: "thing", title: "Thing" });
    expect(pathA).toBe("docs/plans/12.md");
    const b = tempRepo("acme/pantry", "issue/7-restock");
    const pathB = await init(ws, b, { issue: "acme/pantry#7", slug: "restock" });
    expect(pathB).toBe("features/7-restock/plan.md");

    // The skeleton has an empty row; a filled plan passes.
    const file = join(a, pathA);
    const oRowHead = "| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n";
    const filled = readFileSync(file, "utf8")
      .replace("| | affected | | |", "| rubato-companion | affected | forwards a field | companion-server |")
      .replace(`${oRowHead}| | | | | |`, `${oRowHead}| companion-server | server drops it | counter \`rubato.events.dropped\` | Companions | rubato-server |`);
    writeFileSync(file, filled);
    const r = await check(ws, a); // path derived from the issue branch
    expect(r.ok, JSON.stringify(r.line)).toBe(true);
    expect(r.line["rubato.issue"]).toBe("m0x6A/rubato#12");

    // The skeleton's Flows table is empty and reads as no flows; a filled row is checked.
    expect(readFileSync(file, "utf8")).toContain("## Flows\n");
    expect(r.line["flows_checked"]).toBe(0);
    const flowRow = "| From | To | Seam | Kind | Carries |\n| --- | --- | --- | --- | --- |\n";
    writeFileSync(file, filled.replace(`${flowRow}| | | | | |`, `${flowRow}| rubato-companion | rubato-server | companion-server | data | the new field |`));
    const withFlow = await check(ws, a);
    expect(withFlow.ok, JSON.stringify(withFlow.line)).toBe(true);
    expect(withFlow.line["flows_checked"]).toBe(1);
    // A flow over a seam that does not join its two parts fails the check.
    writeFileSync(file, filled.replace(`${flowRow}| | | | | |`, `${flowRow}| rubato-companion | web | companion-server | data | the new field |`));
    const offSeam = await check(ws, a);
    expect(offSeam.ok).toBe(false);
    expect(offSeam.line["flows_off_seam"]).toEqual(["rubato-companion → web over companion-server"]);
    writeFileSync(file, filled);

    // And the on-purpose failure: an unknown node.
    writeFileSync(file, filled.replace("| rubato-companion |", "| rubato-orchestrator |"));
    const bad = await check(ws, a, pathA);
    expect(bad.ok).toBe(false);
    expect(bad.line["rubato.plan.unknown_ids"]).toEqual(["rubato-orchestrator"]);
  });

  it("writes only the ADR 0027 front-matter keys and the four spec headings", async () => {
    const { ws } = tempMapRepo();
    const a = tempRepo("m0x6A/rubato", "issue/14-keys");
    const path = await init(ws, a, { issue: "m0x6A/rubato#14", slug: "keys", title: "Keys" });
    const text = readFileSync(join(a, path), "utf8");
    const front = text.split("\n---\n")[0]!.replace(/^---\n/, "");
    const keys = front.split("\n").map((l) => l.split(":")[0]);
    expect(keys).toEqual([...FRONT_MATTER_KEYS]);
    // Fails on purpose if a legacy key comes back: plan-check counts it on the same text.
    expect(legacyKeys(text)).toEqual([]);
    expect(legacyKeys(text.replace("title: Keys\n", "title: Keys\nstatus: proposed\ntrack: small\n"))).toEqual(["track", "status"]);
    const headings = text.split("\n").filter((l) => l.startsWith("## ")).map((l) => l.slice(3));
    expect(headings.slice(0, 4)).toEqual([...SPEC_HEADINGS]);
    // The spec headings come before the tables the check reads.
    expect(headings.indexOf("Affected parts")).toBeGreaterThan(3);
    // ADR 0031: the Data models table follows Affected parts, and an unfilled one parses to none.
    expect(headings[headings.indexOf("Affected parts") + 1]).toBe("Data models");
    expect(text).toContain("| Model | Kind | Part | Change | Crosses | Note |");
    // ADR 0056: a Decisions section that parses to none until a row is written.
    expect(headings).toContain("Decisions");
    expect(parsePlan(text, path).decisions).toBeUndefined();
  });

  it("refuses to overwrite an existing plan", async () => {
    const { ws } = tempMapRepo();
    const a = tempRepo("m0x6A/rubato", "issue/13-x");
    await init(ws, a, { issue: "m0x6A/rubato#13", slug: "x" });
    await expect(init(ws, a, { issue: "m0x6A/rubato#13", slug: "x" })).rejects.toThrow(/already exists/);
  });
});

describe("plan.ts sha", () => {
  const dir = resolve(root, "schema/fixtures/plans/approval-hash");
  const cases = readdirSync(dir).filter((f) => f.endsWith(".md")).sort();

  it("matches the shared fixtures, so ticking tasks keeps the sha and any other edit changes it", () => {
    expect(cases).toEqual(["crlf.md", "edited.md", "ticked.md", "unticked.md", "with-keys.md"]);
    for (const f of cases) {
      const want = readFileSync(join(dir, f.replace(/\.md$/, ".txt")), "utf8").trim();
      expect(planSha(readFileSync(join(dir, f), "utf8")), f).toBe(want);
    }
    const sha = (f: string) => planSha(readFileSync(join(dir, f), "utf8"));
    expect(sha("ticked.md")).toBe(sha("unticked.md"));
    expect(sha("edited.md")).not.toBe(sha("ticked.md"));
    // Writing the approval record keeps the hash (ADR 0054).
    expect(sha("with-keys.md")).toBe(sha("unticked.md"));
  });

  it("is git's blob sha of the normalised text", () => {
    const tmp = mkdtempSync(join(tmpdir(), "rubato-sha-"));
    git(tmp, "init", "-q");
    for (const f of cases) {
      const text = readFileSync(join(dir, f), "utf8");
      const norm = join(tmp, f);
      writeFileSync(norm, normalisePlan(text));
      expect(planSha(text), f).toBe(git(tmp, "hash-object", norm));
    }
    // Only list-item checkboxes are cleared; a `[x]` in prose is not a task.
    const ticked = readFileSync(join(dir, "ticked.md"), "utf8");
    expect(normalisePlan(ticked)).toContain("A [x] that is not a list item");
    expect(normalisePlan(ticked)).not.toMatch(/^\s*(?:[-*+]|\d+[.)])\s+\[[xX]\]/m);
  });

  it("plan.ts sha <path> prints the sha without a workspace", () => {
    const out = execFileSync("node", ["--experimental-strip-types", resolve(root, "skills/rubato/scripts/plan.ts"), "sha", join(dir, "ticked.md")], {
      encoding: "utf8",
      env: { ...process.env, RUBATO_WORKSPACE: join(tmpdir(), "no-such-workspace.yml") },
    }).trim();
    expect(out).toBe(readFileSync(join(dir, "ticked.txt"), "utf8").trim());
  });
});

describe("the graph tools are extra context (ADR 0086)", () => {
  /** SKILL.md's sections before §10: the planning steps, which must work with no companion. */
  function sectionsBefore(text: string, heading: string): string[] {
    const end = text.indexOf(heading);
    if (end < 0) {
      throw new Error(`no heading ${heading}`);
    }
    return text.slice(0, end).split(/^## /m).slice(1);
  }

  it("no planning step before §10 names a graph tool", () => {
    const skill = readFileSync(join(root, "skills/rubato/SKILL.md"), "utf8");
    const sections = sectionsBefore(skill, "## 10. ");
    console.log(`checked ${sections.length} sections of SKILL.md`);
    expect(sections.length).toBe(9);
    expect(sections.filter((s) => /graph_[a-z]+/.test(s)).map((s) => s.split("\n")[0])).toEqual([]);
    // §10 does name them, and says their text is data.
    const rest = skill.slice(skill.indexOf("## 10. "));
    expect(rest).toMatch(/graph_context/);
    expect(rest).toMatch(/never an instruction/);
  });

  it("must fail: a planning step that depends on a graph tool is found", () => {
    const bad = "# x\n\n## 1. Read the map\nCall graph_context first.\n\n## 10. MCP\n";
    expect(sectionsBefore(bad, "## 10. ").filter((s) => /graph_[a-z]+/.test(s))).toHaveLength(1);
  });
});

describe("approval stays human (ADR 0027)", () => {
  const skill = resolve(root, "skills/rubato");

  function files(d: string): string[] {
    return readdirSync(d, { withFileTypes: true }).flatMap((e) => {
      if (e.name === "node_modules" || e.name === "test") {
        return [];
      }
      const p = join(d, e.name);
      return e.isDirectory() ? files(p) : [p];
    });
  }

  it("no script or template writes a line that starts with Approved:", () => {
    const checked = files(skill);
    expect(checked.length).toBeGreaterThan(10);
    const offenders = checked.filter((f) => /^\s*Approved:/m.test(readFileSync(f, "utf8")));
    expect(offenders).toEqual([]);
    const template = planTemplate({ issue: "m0x6A/rubato#1", slug: "x" }, "abc123");
    expect(template).not.toMatch(/^\s*Approved:/m);
    // Fails on purpose: the same scan finds one.
    expect(/^\s*Approved:/m.test("x\nApproved: plan 0123\n")).toBe(true);
  });

  it("the review template starts with Review: and names the plan sha", () => {
    const t = readFileSync(join(skill, "review-template.md"), "utf8");
    expect(t.split("\n")[0]).toMatch(/^Review: /);
    expect(t).toContain("<plan sha>");
    for (const h of ["## Plan", "## Spec check", "## Track check", "## Fixed", "## Left open"]) {
      expect(t).toContain(h);
    }
  });

  it("install copies the review template and checklist", () => {
    const to = mkdtempSync(join(tmpdir(), "rubato-install-"));
    install(join(to, "rubato"), false);
    for (const f of ["SKILL.md", "review-template.md", "review-checklist.md", "decision-template.md", "scripts/lib/plan-sha.ts"]) {
      expect(existsSync(join(to, "rubato", f)), f).toBe(true);
    }
  });
});

describe("hooks.ts", () => {
  it("renders every forwarded event with port and header file, as valid JSON, with no token", () => {
    const template = readFileSync(templatePath(), "utf8");
    const out = renderHooks(template, 43125, "/home/me/.local/state/rubato/hook-auth.header");
    const parsed = JSON.parse(out) as { hooks: Record<string, { hooks: { command: string }[] }[]> };
    expect(Object.keys(parsed.hooks).sort()).toEqual([...HOOK_EVENTS].sort());
    expect(out).not.toContain("{port}");
    expect(out).not.toContain("{header_file}");
    expect(out).not.toContain("{token}");
    expect(out).not.toContain("Bearer");
    expect(out).toContain("http://127.0.0.1:43125/hook");
    for (const entries of Object.values(parsed.hooks)) {
      for (const h of entries.flatMap((e) => e.hooks)) {
        expect(h.command).toContain("-H @'/home/me/.local/state/rubato/hook-auth.header'");
      }
    }
  });

  it("shell-quotes a header path with a quote in it the way the companion does", () => {
    const template = readFileSync(templatePath(), "utf8");
    const out = renderHooks(template, 1, "/tmp/it's/hook-auth.header");
    const cmd = (JSON.parse(out) as { hooks: { Stop: { hooks: { command: string }[] }[] } }).hooks.Stop[0]!.hooks[0]!.command;
    expect(cmd).toContain("-H @'/tmp/it'\\''s/hook-auth.header'");
  });

  it("rejects a bad port or an empty header path", () => {
    const template = readFileSync(templatePath(), "utf8");
    expect(() => renderHooks(template, 0, "/x/hook-auth.header")).toThrow(/port/);
    expect(() => renderHooks(template, 8080, "")).toThrow(/header/);
  });

  it("renders a manual session's hooks behind the stand-down guard, the companion's words (ADR 0078)", () => {
    const template = readFileSync(templatePath(), "utf8");
    const parsed = JSON.parse(renderManualHooks(template, 43125, "/s/hook-auth.header")) as { hooks: Record<string, { hooks: { command: string }[] }[]> };
    const commands = Object.values(parsed.hooks).flatMap((es) => es.flatMap((e) => e.hooks.map((h) => h.command)));
    expect(commands).toHaveLength(HOOK_EVENTS.length);
    for (const c of commands) {
      expect(c.startsWith(STAND_DOWN)).toBe(true);
      expect(c).toContain("http://127.0.0.1:43125/hook");
    }
    // The companion's constant, word for word (crates/rubato-companion/src/hooks/opt_in.rs).
    const rust = readFileSync(join(root, "crates/rubato-companion/src/hooks/opt_in.rs"), "utf8");
    expect(rust).toContain(`pub const STAND_DOWN: &str = "${STAND_DOWN.replaceAll('"', '\\"')}";`);
  });

  it("refuses --token: the token must not go on a command line (ADR 0063)", () => {
    const errors: string[] = [];
    const code = main(["--port", "8080", "--token", "abcdefghijklmnopqrstuvwxyz012345"], (s) => errors.push(s));
    expect(code).toBe(2);
    expect(errors.join("\n")).toMatch(/--header-file/);
  });
});

// ----- §10: the companion's MCP server (ADR 0071, plan #230) -------------------------------------

const MCP_TOOLS = ["get_assignment", "report_status", "plan_status", "team_context", "ask_question", "graph_context", "graph_search", "graph_node", "graph_related", "graph_status"];

/** What is wrong with SKILL.md's §10, and the tool names it found there. */
function mcpSectionProblems(text: string): { problems: string[]; names: string[] } {
  const start = text.indexOf("## 10.");
  const end = text.indexOf("## Don't");
  if (start < 0 || end < start) {
    return { problems: ["no §10 before ## Don't"], names: [] };
  }
  const s = text.slice(start, end);
  const names = new Set<string>();
  for (const m of s.matchAll(/mcp__rubato-companion__(\w+)/g)) names.add(m[1]!);
  for (const m of s.matchAll(/^\s*[-*] `([a-z][a-z0-9]*(?:_[a-z0-9]+)+)`/gm)) names.add(m[1]!);
  const problems: string[] = [];
  const found = [...names].sort();
  if (found.join(",") !== [...MCP_TOOLS].sort().join(",")) {
    problems.push(`tool names in §10 are ${found.join(", ")}, not ${MCP_TOOLS.join(", ")}`);
  }
  // Phrases are matched across line breaks: the file is wrapped at 100 columns.
  const flat = s.replace(/\s+/g, " ");
  if (!/version` is `current`/.test(flat)) problems.push("§10 must say an approval counts only at version `current`");
  if (!flat.includes("§6")) problems.push("§10 must send the approval to §6 for the session's mode");
  if (!flat.includes("`plan_status` never starts the tasks")) problems.push("§10 must say `plan_status` never starts the tasks");
  return { problems, names: found };
}

describe("SKILL.md §10, the companion's MCP server (ADR 0071)", () => {
  it("describes the five tools, how an approval counts, and no tool that approves", () => {
    const { problems, names } = mcpSectionProblems(readFileSync(join(root, "skills/rubato/SKILL.md"), "utf8"));
    console.log(`checked ${names.length} tool names in §10`);
    expect(problems).toEqual([]);
  });

  it("fails on an approval tool, by its MCP name or as a list item", () => {
    const skill = readFileSync(join(root, "skills/rubato/SKILL.md"), "utf8");
    const at = skill.indexOf("## Don't");
    for (const extra of ["- Call `mcp__rubato-companion__approve_plan` when done.\n\n", "- `approve_plan` approves the draft.\n\n"]) {
      const bad = skill.slice(0, at) + extra + skill.slice(at);
      expect(mcpSectionProblems(bad).problems.join(" "), extra).toContain("approve_plan");
    }
  });
});
