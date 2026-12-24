#!/usr/bin/env -S node --experimental-strip-types
/**
 * Print the system map for the session: every node and seam id the plan may use, the map's
 * git sha (`rubato.map.version`), and the plan path for the current repo. Validates the map
 * against the schema first; a map that fails is refused, not offered.
 *
 * With several maps in local.yml (ADR 0045), every map that names the session's repo is printed,
 * each in its own section, and the plan may name ids from any of them. A `rubato.map.select`
 * line on stderr says which.
 *
 *   map.ts [--json] [--cwd <dir>]
 */
import { existsSync } from "node:fs";
import { planCheck, schemaDir } from "./lib/vendor.ts";
import { headSha, originRepo } from "./lib/git.ts";
import { loadWorkspace, type MapClone, mapFile, matchedMaps, repoForCwd, selectLine, type Workspace } from "./lib/local.ts";
import { call, runCommand } from "./otel-emit.ts";

export interface MapSummary {
  map_file: string;
  map_version: string;
  name: string;
  nodes: { id: string; kind: string; repo?: string; description?: string; people?: string[] }[];
  seams: { id: string; from: string; to: string; owner: string; carries?: string; description?: string; flows?: { kind: string; from: string; to: string; carries: string }[] }[];
  scenarios: { id: string; name: string; description?: string; steps: { seam: string; from: string; to: string; kind: string; carries: string; says?: string }[] }[];
  /** Retired ids (ADR 0077): still declared, so merged plans check, but never ids to name now. */
  retired: { id: string; what: "node" | "seam"; adr: string }[];
  repo: string | null;
  plan_path_template: string;
}

export async function summarize(ws: Workspace, cwd: string, m: MapClone = ws.map): Promise<MapSummary> {
  const { map: mapMod } = await planCheck();
  const file = mapFile(ws, m);
  if (!existsSync(file)) {
    throw new Error(`map file ${file} not found; is ${m.repo} cloned at ${m.local}?`);
  }
  const map = mapMod.loadMap(file, schemaDir());
  const repo = repoForCwd(ws, cwd)?.name ?? originRepo(cwd);
  const override = repo ? map.repos?.find((r) => r.name === repo)?.plan_path : undefined;
  return {
    map_file: file,
    map_version: headSha(m.local),
    name: map.name,
    nodes: map.nodes.filter((n) => n.retired === undefined).map((n) => {
      const out: MapSummary["nodes"][number] = { id: n.id, kind: n.kind };
      if (n.repo) {
        out.repo = n.repo;
      }
      if (n.description) {
        out.description = n.description;
      }
      if (n.people?.length) {
        out.people = n.people;
      }
      return out;
    }),
    seams: (map.seams ?? []).filter((s) => s.retired === undefined).map((s) => {
      const out: MapSummary["seams"][number] = { id: s.id, from: s.from, to: s.to, owner: s.owner };
      if (s.carries) {
        out.carries = s.carries;
      }
      if (s.description) {
        out.description = s.description;
      }
      if (s.flows?.length) {
        out.flows = s.flows.map((f) => ({ kind: f.kind, from: f.from, to: f.to, carries: f.carries }));
      }
      return out;
    }),
    // Each step printed with the flow it resolves to, so `carries` is always there (ADR 0024).
    scenarios: (map.scenarios ?? []).map((sc) => {
      const out: MapSummary["scenarios"][number] = {
        id: sc.id,
        name: sc.name,
        steps: sc.steps.map((step) => {
          const seam = (map.seams ?? []).find((x) => x.id === step.seam);
          const flow = seam ? mapMod.flowsMatching(seam, step)[0] : undefined;
          const s: MapSummary["scenarios"][number]["steps"][number] = {
            seam: step.seam,
            from: step.from,
            to: step.to,
            kind: step.kind,
            carries: flow?.carries ?? step.carries ?? "",
          };
          if (step.says) {
            s.says = step.says;
          }
          return s;
        }),
      };
      if (sc.description) {
        out.description = sc.description;
      }
      return out;
    }),
    retired: [
      ...map.nodes.flatMap((n) => (n.retired === undefined ? [] : [{ id: n.id, what: "node" as const, adr: n.retired }])),
      ...(map.seams ?? []).flatMap((s) => (s.retired === undefined ? [] : [{ id: s.id, what: "seam" as const, adr: s.retired }])),
    ],
    repo,
    plan_path_template: override ?? "docs/plans/{issue}.md",
  };
}

export function render(s: MapSummary): string {
  const lines = [
    `# System map: ${s.name}`,
    `map: ${s.map_file} @ ${s.map_version} (rubato.map.version)`,
    `repo: ${s.repo ?? "(not a connected repo)"}; plan path: ${s.plan_path_template}`,
    `${s.nodes.length} nodes, ${s.seams.length} seams, ${s.retired.length} retired`,
    "",
    "## Nodes (use these ids, invent none)",
    ...s.nodes.map((n) => `- ${n.id} [${n.kind}]${n.repo ? ` ${n.repo}` : ""}${n.description ? ` — ${n.description}` : ""}${n.people?.length ? ` (people: ${n.people.join(", ")})` : ""}`),
    "",
    "## Seams (each one you touch needs an O-row)",
    ...s.seams.flatMap((x) => [
      `- ${x.id}: ${x.from} → ${x.to}, owner ${x.owner}${x.carries ? ` — ${x.carries}` : ""}`,
      // One line per flow, so a plan's Flows table can name what already crosses the seam.
      ...(x.flows ?? []).map((f) => `  - ${f.kind}: ${f.from} → ${f.to}: ${f.carries}`),
    ]),
    ...(s.scenarios.length
      ? [
          "",
          "## Scenarios (journeys over the flows above; not ids a plan may name)",
          ...s.scenarios.flatMap((sc) => [
            `- ${sc.id}: ${sc.name}${sc.description ? ` — ${sc.description}` : ""}`,
            ...sc.steps.map((st, i) => `  ${i + 1}. ${st.kind}: ${st.from} → ${st.to} over ${st.seam}: ${st.carries}${st.says ? ` — ${st.says}` : ""}`),
          ]),
        ]
      : []),
    ...(s.retired.length
      ? [
          "",
          "## Retired (do not use)",
          "Still declared, so the plans that named them still check (ADR 0077); name none of them now.",
          ...s.retired.map((r) => `- ${r.id} (${r.what}), retired by ADR ${r.adr}`),
        ]
      : []),
  ];
  return lines.join("\n");
}

async function main(argv: string[]): Promise<number> {
  const json = argv.includes("--json");
  const cwdIdx = argv.indexOf("--cwd");
  const cwd = cwdIdx >= 0 ? (argv[cwdIdx + 1] ?? process.cwd()) : process.cwd();
  try {
    const ws = loadWorkspace();
    const { map: mapMod } = await planCheck();
    const repo = repoForCwd(ws, cwd)?.name ?? originRepo(cwd);
    const matched = call("system-map", () => matchedMaps(ws, repo, (file) => {
      if (!existsSync(file)) {
        throw new Error(`map file ${file} not found; is its repo cloned?`);
      }
      return mapMod.loadMap(file, schemaDir());
    }));
    console.error(selectLine(repo, matched.length, ws.maps.length));
    if (matched.length === 0) {
      console.error(`no map in local.yml names ${repo ?? "this repo"}; listed: ${ws.maps.map((m) => m.repo).join(", ")}`);
      return 3;
    }
    const all: MapSummary[] = [];
    for (const m of matched) {
      all.push(await summarize(ws, cwd, m.clone));
    }
    if (json) {
      console.log(JSON.stringify(all.length === 1 ? all[0] : all, null, 2));
    } else {
      console.log(all.length === 1 ? render(all[0] as MapSummary) : all.map((s, i) => `<!-- map ${i + 1} of ${all.length} -->\n${render(s)}`).join("\n\n"));
    }
    return 0;
  } catch (e) {
    console.error(e instanceof Error ? e.message : String(e));
    return 2;
  }
}

if (process.argv[1] && import.meta.url.endsWith(process.argv[1].replace(/^.*\//, ""))) {
  const argv = process.argv.slice(2);
  process.exitCode = await runCommand("rubato", "map", () => main(argv));
}
