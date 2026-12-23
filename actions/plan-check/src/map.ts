/**
 * Load `system-map.yml`, validate it against `schema/system-map.schema.json`, and run the
 * structural checks the Rust side runs in `SystemMap::validate` (ADR 0007).
 */
import { readFileSync } from "node:fs";
import { parse as parseYaml } from "yaml";
import { validator } from "./schema.ts";

export interface MapNode {
  id: string;
  kind: "context" | "contract" | "external";
  repo?: string;
  path?: string;
  description?: string;
  /** The service this part is, as it emits itself (ADR 0059). */
  service?: ServiceId;
  /** GitHub logins of the people who answer for this part (ADR 0094). */
  people?: string[];
  /** The ADR that retired this part (ADR 0077): still declared, drawn and offered nowhere. */
  retired?: string;
}

/** OpenTelemetry `service.namespace` and `service.name`; no namespace only where none is emitted. */
export interface ServiceId {
  namespace?: string;
  name: string;
}

export interface Seam {
  id: string;
  from: string;
  to: string;
  carries?: string;
  owner: string;
  guard?: string;
  description?: string;
  /** What crosses the seam, one entry per thing and direction (ADR 0017). */
  flows?: Flow[];
  /** The ADR that retired this seam (ADR 0077); a retired seam declares no flows. */
  retired?: string;
}

export interface Flow {
  kind: "data" | "control";
  from: string;
  to: string;
  carries: string;
}

/** Whether a flow from `from` to `to` runs along the seam: its two nodes, either way. */
export function seamJoins(s: Seam, from: string, to: string): boolean {
  return (from === s.from && to === s.to) || (from === s.to && to === s.from);
}

/** A named journey: ordered steps over declared flows (ADR 0024). */
export interface Scenario {
  id: string;
  name: string;
  description?: string;
  steps: ScenarioStep[];
}

/** One declared flow on `seam`, picked by kind and direction, and `carries` when two match. */
export interface ScenarioStep {
  seam: string;
  from: string;
  to: string;
  kind: "data" | "control";
  carries?: string;
  says?: string;
}

/** The declared flows a step could mean. Same rule as `Seam::flows_matching` in Rust. */
export function flowsMatching(s: Seam, step: ScenarioStep): Flow[] {
  return (s.flows ?? []).filter(
    (f) => f.kind === step.kind && f.from === step.from && f.to === step.to && (step.carries === undefined || step.carries === f.carries),
  );
}

export interface RepoRef {
  name: string;
  plan_path?: string;
}

export interface SystemMap {
  version: number;
  name: string;
  owner_rule?: string;
  repos?: RepoRef[];
  nodes: MapNode[];
  seams?: Seam[];
  scenarios?: Scenario[];
}

export class MapError extends Error {
  readonly problems: string[];

  constructor(message: string, problems: string[]) {
    super(message);
    this.name = "MapError";
    this.problems = problems;
  }
}

export function structuralProblems(map: SystemMap): string[] {
  const problems: string[] = [];
  const seen = new Set<string>();
  for (const id of [...map.nodes.map((n) => n.id), ...(map.seams ?? []).map((s) => s.id), ...(map.scenarios ?? []).map((s) => s.id)]) {
    if (seen.has(id)) {
      problems.push(`duplicate id ${JSON.stringify(id)}`);
    }
    seen.add(id);
  }
  // A service is one part (ADR 0059), as `SystemMap::validate` checks.
  const services = new Map<string, string>();
  for (const n of map.nodes) {
    if (!n.service) {
      continue;
    }
    const key = JSON.stringify([n.service.namespace ?? null, n.service.name]);
    const first = services.get(key);
    if (first !== undefined) {
      const shown = n.service.namespace ? `${n.service.namespace}/${n.service.name}` : n.service.name;
      problems.push(`parts ${JSON.stringify(first)} and ${JSON.stringify(n.id)} both name service ${JSON.stringify(shown)}; a service is one part`);
    } else {
      services.set(key, n.id);
    }
  }
  const nodeIds = new Set(map.nodes.map((n) => n.id));
  for (const s of map.seams ?? []) {
    for (const node of [s.from, s.to]) {
      if (!nodeIds.has(node)) {
        problems.push(`seam ${JSON.stringify(s.id)} references unknown node ${JSON.stringify(node)}`);
      }
    }
    if (s.owner !== s.from && s.owner !== s.to) {
      problems.push(`seam ${JSON.stringify(s.id)} owner ${JSON.stringify(s.owner)} is neither its from nor its to side`);
    }
    for (const f of s.flows ?? []) {
      if (!seamJoins(s, f.from, f.to)) {
        problems.push(`seam ${JSON.stringify(s.id)} has a flow from ${JSON.stringify(f.from)} to ${JSON.stringify(f.to)}, which are not its two nodes`);
      }
    }
  }
  // ADR 0077: a retired part is consistent. Nodes first, then seams, in map order, as
  // `SystemMap::validate` says it, word for word.
  const adr = (v: string) => /^[0-9]{4}$/.test(v);
  const retiredNodes = new Set(map.nodes.filter((n) => n.retired !== undefined).map((n) => n.id));
  for (const n of map.nodes) {
    if (n.retired === undefined) {
      continue;
    }
    if (!adr(n.retired)) {
      problems.push(`node ${JSON.stringify(n.id)} retired ${JSON.stringify(n.retired)} is not an ADR number (four digits)`);
    }
    if (n.service) {
      const shown = n.service.namespace ? `${n.service.namespace}/${n.service.name}` : n.service.name;
      problems.push(`node ${JSON.stringify(n.id)} is retired but names service ${JSON.stringify(shown)}; a retired part matches no traffic`);
    }
  }
  for (const s of map.seams ?? []) {
    if (s.retired !== undefined) {
      if (!adr(s.retired)) {
        problems.push(`seam ${JSON.stringify(s.id)} retired ${JSON.stringify(s.retired)} is not an ADR number (four digits)`);
      }
      if ((s.flows ?? []).length > 0) {
        problems.push(`seam ${JSON.stringify(s.id)} is retired but declares flows`);
      }
    } else {
      for (const end of [s.from, s.to]) {
        if (retiredNodes.has(end)) {
          problems.push(`seam ${JSON.stringify(s.id)} is live but ends at retired node ${JSON.stringify(end)}`);
        }
      }
    }
  }
  const q = JSON.stringify;
  for (const sc of map.scenarios ?? []) {
    if (sc.steps.length === 0) {
      problems.push(`scenario ${q(sc.id)} has no steps`);
    }
    sc.steps.forEach((step, i) => {
      const seam = (map.seams ?? []).find((s) => s.id === step.seam);
      if (!seam) {
        problems.push(`scenario ${q(sc.id)} step ${i + 1} names unknown seam ${q(step.seam)}`);
        return;
      }
      const n = flowsMatching(seam, step).length;
      const at = `scenario ${q(sc.id)} step ${i + 1} on seam ${q(step.seam)}`;
      if (n === 0) {
        const carrying = step.carries === undefined ? "" : ` carrying ${q(step.carries)}`;
        problems.push(`${at}: no declared ${step.kind} flow from ${q(step.from)} to ${q(step.to)}${carrying}`);
      } else if (n > 1) {
        problems.push(`${at}: ${n} declared ${step.kind} flows from ${q(step.from)} to ${q(step.to)}; name one with carries`);
      }
    });
  }
  return problems;
}

/** Parse and validate map text. Throws `MapError` listing every problem. */
export function loadMapText(text: string, schemaDir: string): SystemMap {
  const data = parseYaml(text) as unknown;
  const validate = validator(schemaDir, "system-map.schema.json");
  if (!validate(data)) {
    const problems = (validate.errors ?? []).map((e) => `${e.instancePath || "/"} ${e.message ?? ""}`.trim());
    throw new MapError("system map fails schema/system-map.schema.json", problems);
  }
  const map = data as SystemMap;
  const problems = structuralProblems(map);
  if (problems.length) {
    throw new MapError("system map has structural problems", problems);
  }
  return map;
}

export function loadMap(path: string, schemaDir: string): SystemMap {
  return loadMapText(readFileSync(path, "utf8"), schemaDir);
}

/** The retired node and seam ids of a map (ADR 0077): still declared, so in `mapIds` too. */
export function retiredMapIds(map: SystemMap): Set<string> {
  return new Set([...map.nodes.filter((n) => n.retired !== undefined).map((n) => n.id), ...(map.seams ?? []).filter((s) => s.retired !== undefined).map((s) => s.id)]);
}

/** Every id a plan may reference. */
export function mapIds(map: SystemMap): Set<string> {
  return new Set([...map.nodes.map((n) => n.id), ...(map.seams ?? []).map((s) => s.id)]);
}
