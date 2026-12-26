#!/usr/bin/env -S node --experimental-strip-types
/**
 * End to end (docs/plans/v0.md task 7): two connected repos (an auth provider and a consumer),
 * three issues through the flow with the real rubato-server and rubato-companion, a Claude Code
 * stand-in that runs the injected hooks and pushes a plan, an OTLP receiver, and the plan check
 * over the plans that came back. Prints the progress transitions it observed and a summary.
 *
 *   node --experimental-strip-types e2e/run.ts        (after `cargo build --workspace`)
 *   KEEP=1 keeps the temp directory; VERBOSE=1 streams server and companion logs.
 */
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { existsSync, globSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { CheckLog, type CheckKey } from "./run-checks.ts";
import { callPairs, spansOf, spansOfJson, type OtlpSpan } from "./otlp-spans.ts";
import { randomBytes } from "node:crypto";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const T = `/tmp/rubato-e2e-${process.pid}`;
const BIN = { server: `${ROOT}/target/debug/rubato-server`, companion: `${ROOT}/target/debug/rubato-companion` };
const children: ChildProcess[] = [];
// Each problem is recorded against the check it belongs to (e2e/run-checks.ts, issue #198), and
// the results go to e2e/results/run.json (RUBATO_E2E_RESULTS) after every run, a failed one too.
const checks = new CheckLog();
const RESULTS = process.env["RUBATO_E2E_RESULTS"] ?? `${ROOT}/e2e/results/run.json`;
const started = Date.now();
const log = (msg: string) => console.log(`[${((Date.now() - started) / 1000).toFixed(1).padStart(5)}s] ${msg}`);
const fail = (msg: string): never => {
  throw new Error(msg);
};

function sh(cwd: string, cmd: string, args: string[], env: Record<string, string> = {}): string {
  return execFileSync(cmd, args, { cwd, encoding: "utf8", env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] }).trim();
}
const git = (cwd: string, ...args: string[]) => sh(cwd, "git", ["-c", "user.name=e2e", "-c", "user.email=e2e@acme.test", ...args]);

function makeRepo(name: string): { clone: string; bare: string } {
  const short = name.split("/")[1] as string;
  const bare = `${T}/origins/${name}.git`;
  mkdirSync(bare, { recursive: true });
  git(bare, "init", "-q", "--bare", "-b", "main");
  const clone = `${T}/repos/${short}`;
  mkdirSync(`${clone}/docs`, { recursive: true });
  git(dirname(clone), "init", "-q", "-b", "main", short);
  writeFileSync(`${clone}/README.md`, `# ${name}\n`);
  writeFileSync(`${clone}/docs/.keep`, "");
  git(clone, "add", "-A");
  git(clone, "commit", "-q", "-m", "init");
  git(clone, "remote", "add", "origin", bare);
  git(clone, "push", "-q", "-u", "origin", "main");
  return { clone, bare };
}

async function waitFor<T>(what: string, timeoutMs: number, probe: () => Promise<T | null | undefined | false>): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const v = await probe().catch(() => null);
    if (v) {
      return v;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  return fail(`timed out waiting for ${what}`);
}

function spawnLogged(name: string, cmd: string, args: string[], env: Record<string, string>, cwd = T): ChildProcess {
  const child = spawn(cmd, args, { cwd, env: { ...process.env, ...env, TMUX: "" }, stdio: ["ignore", "pipe", "pipe"] });
  const out = `${T}/${name}.log`;
  writeFileSync(out, "");
  for (const stream of [child.stdout, child.stderr]) {
    stream?.on("data", (d) => {
      writeFileSync(out, d, { flag: "a" });
      if (process.env["VERBOSE"]) {
        process.stdout.write(`${name}| ${d}`);
      }
    });
  }
  children.push(child);
  return child;
}

type Overview = { issues: { draft?: { branch: string; rev: number; plan_sha: string }; issue: { repo: string; number: number }; progress: { state: string; reason?: string }; sessions?: { status: string; source: string; spend_usd?: number }[]; plan?: unknown }[]; findings: { kind: string; issue?: { number: number }; seam?: string; issues?: { number: number }[] }[]; companions: { connected: boolean; user: string }[] };

async function main() {
  for (const b of Object.values(BIN)) {
    if (!existsSync(b)) {
      fail(`${b} missing; run cargo build --workspace`);
    }
  }
  for (const d of ["tmux", "state", "origins", "repos", "map", "home/.config/rubato"]) {
    mkdirSync(`${T}/${d}`, { recursive: true });
  }

  // 1. The team's map repo and the two connected repos.
  writeFileSync(`${T}/map/system-map.yml`, readFileSync(`${ROOT}/e2e/fixtures/team-map.yml`));
  git(`${T}/map`, "init", "-q", "-b", "main");
  git(`${T}/map`, "add", "-A");
  git(`${T}/map`, "commit", "-q", "-m", "map");
  const auth = makeRepo("acme/auth");
  const pantry = makeRepo("acme/pantry");
  log("repos ready: acme/auth (auth provider), acme/pantry (consumer); map at " + `${T}/map/system-map.yml`);

  // 2. An OTLP receiver: counts posts per path and remembers which rubato.* names it saw, and
  //    which names each binary exported in its metrics bodies (metric names and attribute keys)
  //    and in its traces bodies (span names), keyed by the service.name string in the body.
  const otlp = { posts: new Map<string, number>(), names: new Set<string>(), metrics: new Map<string, Set<string>>(), traces: new Map<string, Set<string>>(), spans: [] as OtlpSpan[], unread: [] as string[] };
  const receiver = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const raw = Buffer.concat(chunks);
      const body = raw.toString("latin1");
      if (req.url === "/v1/traces") {
        // Decoded too (plan 287): which span is whose child, across the two binaries.
        try {
          // The server's own export is protobuf; the web's spans it relays are JSON (ADR 0082).
          const json = String(req.headers["content-type"] ?? "").includes("json");
          otlp.spans.push(...(json ? spansOfJson(JSON.parse(raw.toString("utf8"))) : spansOf(raw)));
        } catch (e) {
          otlp.unread.push(String(e));
        }
      }
      otlp.posts.set(req.url ?? "?", (otlp.posts.get(req.url ?? "?") ?? 0) + 1);
      for (const m of body.matchAll(/rubato\.[a-z_.]+/g)) {
        otlp.names.add(m[0]);
      }
      const service = ["rubato-server", "rubato-companion"].find((n) => body.includes(n));
      const perBinary = req.url === "/v1/metrics" ? otlp.metrics : req.url === "/v1/traces" ? otlp.traces : undefined;
      if (perBinary && service) {
        const seen = perBinary.get(service) ?? new Set<string>();
        for (const m of body.matchAll(/rubato\.[a-z_.]+/g)) {
          seen.add(m[0]);
        }
        perBinary.set(service, seen);
      }
      res.writeHead(200, { "content-type": "application/x-protobuf" }).end();
    });
  });
  await new Promise<void>((ok) => receiver.listen(0, "127.0.0.1", () => ok()));
  const otlpUrl = `http://127.0.0.1:${(receiver.address() as { port: number }).port}`;

  // 3. The server, reading branches and plans from the local bare repos.
  const port = 18100 + (process.pid % 400);
  const url = `http://127.0.0.1:${port}`;
  spawnLogged("server", BIN.server, [], {
    RUBATO_BIND: `127.0.0.1:${port}`,
    RUBATO_PUBLIC_URL: url,
    RUBATO_DEV_USER: "m0x6A",
    RUBATO_DATABASE_URL: `sqlite://${T}/server.db?mode=rwc`,
    RUBATO_MAP_FILE: `${T}/map/system-map.yml`,
    RUBATO_LOCAL_REPOS: `acme/auth=${auth.bare},acme/pantry=${pantry.bare}`,
    RUBATO_GITHUB_POLL_SECS: "5",
    // Plans are approved in Rubato (ADR 0054). The first three sessions still plan in Git: their
    // companion has no rubato skill installed, so it cannot hand off.
    RUBATO_COMMENT_APPROVALS_UNTIL: "2026-01-01T00:00:00Z",
    // The context graph of the two repositories, built from `git archive` (ADR 0084).
    RUBATO_CONTEXT_GRAPH: "1",
    RUBATO_WEB_DIST: `${ROOT}/web/dist`,
    OTEL_EXPORTER_OTLP_ENDPOINT: otlpUrl,
    OTEL_METRIC_EXPORT_INTERVAL: "2000",
    OTEL_BSP_SCHEDULE_DELAY: "1000",
    RUST_LOG: "info",
  });
  await waitFor("server health", 20_000, () => fetch(`${url}/api/health`).then((r) => r.ok));
  const api = async <T>(method: string, path: string, body?: unknown): Promise<T> => {
    const init: RequestInit = { method };
    if (body !== undefined) {
      init.headers = { "content-type": "application/json" };
      init.body = JSON.stringify(body);
    }
    const r = await fetch(`${url}${path}`, init);
    if (!r.ok) {
      fail(`${method} ${path}: ${r.status} ${await r.text()}`);
    }
    const text = await r.text();
    return text ? (JSON.parse(text) as T) : (undefined as T);
  };
  log(`server up at ${url}; map loaded from file`);

  // 4. Pair the companion with the real `pair` subcommand: read the code it prints, approve it as the human.
  const pair = spawnLogged("pair", BIN.companion, ["pair", "--server", url, "--state-dir", `${T}/state`], { HOME: `${T}/home` });
  const code = await waitFor("pairing code", 20_000, async () => /code: ([A-Z0-9]{4}-[A-Z0-9]{4})/.exec(readFileSync(`${T}/pair.log`, "utf8"))?.[1]);
  await api("POST", "/api/pair/approve", { user_code: code });
  await new Promise<void>((ok, bad) => pair.on("exit", (c) => (c === 0 ? ok() : bad(new Error(`pair exited ${c}: ${readFileSync(`${T}/pair.log`, "utf8")}`)))));
  log(`companion paired with code ${code}`);
  checks.reach("pairing", 1);

  // 5. The developer's workspace.yml and the companion daemon.
  writeFileSync(
    `${T}/workspace.yml`,
    [
      `server_url: ${url}`,
      "map:",
      "  repo: acme/map",
      "  path: system-map.yml",
      `  local: ${T}/map`,
      "repos:",
      `  - name: acme/auth`,
      `    local: ${auth.clone}`,
      `  - name: acme/pantry`,
      `    local: ${pantry.clone}`,
      "otel:",
      `  endpoint: ${otlpUrl}`,
      "  protocol: http/protobuf",
      "companion:",
      `  claude_command: ${ROOT}/e2e/claude`,
      `  tmux_tmpdir: ${T}/tmux`,
      "  limits:",
      "    heartbeat_interval_secs: 2",
      "    team_poll_interval_secs: 2",
      "    session_stale_secs: 120",
      "    companion_silent_secs: 600",
      "    plan_poll_interval_secs: 60",
      "    github_poll_interval_secs: 60",
      "  pricing:",
      '    "claude-":',
      "      input: 3",
      "      output: 15",
      "      cache_read: 0.3",
      "      cache_write: 3.75",
      "",
    ].join("\n"),
  );
  // What a session of this developer's finds in its home: who commits, and the skill's settings.
  writeFileSync(`${T}/home/.gitconfig`, "[user]\n\tname = e2e\n\temail = e2e@acme.test\n");
  writeFileSync(`${T}/home/.config/rubato/local.yml`, readFileSync(`${T}/workspace.yml`));
  const startCompanion = (name: string) =>
    spawnLogged(name, BIN.companion, ["run", "--workspace", `${T}/workspace.yml`, "--state-dir", `${T}/state`], {
      HOME: `${T}/home`,
      RUBATO_STANDIN_PLANS: `${ROOT}/e2e/fixtures/plans`,
      OTEL_METRIC_EXPORT_INTERVAL: "2000",
      OTEL_BSP_SCHEDULE_DELAY: "1000",
      RUST_LOG: "info",
    });
  const companion = startCompanion("companion");
  const overview = () => api<Overview>("GET", "/api/t/default/w/default/overview");
  await waitFor("companion connected", 20_000, async () => (await overview()).companions.some((c) => c.connected && c.user === "m0x6A"));
  log("companion connected");

  // 6. Three issues: pin, launch, and follow the progress model.
  const issues = [
    { repo: "acme/auth", number: 1, target: { kind: "node", id: "auth-service" }, slug: "introspection" },
    { repo: "acme/pantry", number: 1, target: { kind: "node", id: "pantry-api" }, slug: "validate-tokens" },
    { repo: "acme/pantry", number: 2, target: { kind: "seam", id: "pantry-web-api" }, slug: "login-header" },
  ];
  const seen = new Map<string, string[]>();
  const record = (ov: Overview) => {
    for (const s of ov.issues) {
      const key = `${s.issue.repo}#${s.issue.number}`;
      const states = seen.get(key);
      if (states && states[states.length - 1] !== s.progress.state) {
        states.push(s.progress.state);
        log(`${key}: ${s.progress.state}${s.progress.reason ? ` (${s.progress.reason})` : ""}`);
      }
    }
  };
  for (const i of issues) {
    seen.set(`${i.repo}#${i.number}`, []);
    await api("POST", "/api/t/default/w/default/pins", { issue: { repo: i.repo, number: i.number }, target: i.target });
    // Planned is read here, between the pin and the launch: read only after all three launches,
    // a fast session was already Designing and the path started there (seen on CI 2026-11-19
    // twice and 2026-11-25).
    record(await overview());
    const r = await api<{ command: { branch: string; session_id: string } }>("POST", "/api/t/default/w/default/launch", { issue: { repo: i.repo, number: i.number }, slug: i.slug });
    log(`launched ${i.repo}#${i.number} on ${r.command.branch} (pinned to ${i.target.kind} ${i.target.id})`);
  }
  // An issue is Designed as soon as its plan is pushed, which is before the session's last
  // hooks. Wait for the sessions to finish too, or the checks below race the Stop hook.
  // What the team settled is there when an agent reads it first (ADR 0093, #400): not a poll tick
  // (5 s here, a minute in use) after the launch, but as soon as the server hears of it.
  type McpServer = { url: string; headers: Record<string, string> };
  const mcpServers = () => globSync(`${T}/state/launches/*/mcp.json`).map((f) => Object.values((JSON.parse(readFileSync(f, "utf8")) as { mcpServers: Record<string, McpServer> }).mcpServers)[0]!);
  const mcpCall = async (to: McpServer, id: number, name: string, args: object) => {
    const r = await fetch(to.url, {
      method: "POST",
      headers: { ...to.headers, "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } }),
    });
    return await r.text();
  };
  {
    const from = Date.now();
    await waitFor("each launched agent can read the team's context", 20_000, async () => {
      const answers = await Promise.all(mcpServers().map((s) => mcpCall(s, 4, "team_context", {})));
      return answers.length === issues.length && answers.every((a) => a.includes("known") && !a.includes("unknown")) ? true : null;
    });
    const ms = Date.now() - from;
    checks.reach("agent-question", 1);
    log(`team context: readable ${ms} ms after the launches`);
    if (ms > 2500) {
      checks.problem("agent-question", `a launched agent read "unknown" for ${ms} ms: it waited for the poll`);
    }
  }
  const standinGlob = `${T}/repos/*-worktrees/**/.claude-standin.log`;
  const finished = () => globSync(standinGlob).filter((f) => /^(DONE|ERROR)/m.test(readFileSync(f, "utf8"))).length;
  // Designed can come from the draft (ADR 0053) before the server's next poll reads the plan on
  // the branch; launches without tmux-ide (ADR 0070) start fast enough for that to show, so the
  // wait is for both.
  const final = await waitFor("all three issues Designed with their plans read and all three sessions finished", 150_000, async () => {
    const ov = await overview();
    record(ov);
    const done = issues.every((i) => {
      const s = ov.issues.find((x) => x.issue.repo === i.repo && x.issue.number === i.number);
      return s?.progress.state === "designed" && s.plan;
    });
    return done && finished() === issues.length ? ov : null;
  });

  // 7. Assertions.
  checks.reach("progress", issues.length);
  checks.reach("spend", issues.length);
  checks.reach("plans", issues.length);
  for (const i of issues) {
    const s = final.issues.find((x) => x.issue.repo === i.repo && x.issue.number === i.number)!;
    const path = seen.get(`${i.repo}#${i.number}`) ?? [];
    if (path[0] !== "planned" || path[path.length - 1] !== "designed") {
      checks.problem("progress", `${i.repo}#${i.number} went ${path.join(" → ")}; expected planned first and designed last`);
    }
    if (!s.sessions?.some((x) => x.source === "hook")) {
      checks.problem("hooks", `${i.repo}#${i.number} has no hook-sourced session`);
    }
    if (!s.sessions?.some((x) => (x.spend_usd ?? 0) > 0)) {
      checks.problem("spend", `${i.repo}#${i.number} has no spend from the transcript`);
    }
    if (!s.plan) {
      checks.problem("plans", `${i.repo}#${i.number} has no plan`);
    }
  }
  // The overview is sampled every 250 ms, so a short session can pass its live states between
  // two samples; across the three issues the live states must have been seen.
  const allStates = new Set([...seen.values()].flat());
  checks.reach("live-states", seen.size);
  if (!allStates.has("designing") && !allStates.has("building")) {
    checks.problem("live-states", `no issue was ever observed designing or building: ${JSON.stringify([...seen])}`);
  }
  checks.reach("collision", final.findings.length);
  const collision = final.findings.find((f) => f.kind === "seam_collision" && f.seam === "auth-contract-pantry");
  if (!collision || (collision.issues?.length ?? 0) !== 2) {
    checks.problem("collision", `expected a seam collision on auth-contract-pantry between acme/auth#1 and acme/pantry#1, got ${JSON.stringify(final.findings)}`);
  }
  const standinLogs = globSync(standinGlob);
  checks.reach("hooks", standinLogs.length);
  checks.reach("session-telemetry", standinLogs.length);
  if (standinLogs.length !== 3) {
    checks.problem("hooks", `expected 3 stand-in logs, found ${standinLogs.length}`);
  }
  for (const f of standinLogs) {
    const text = readFileSync(f, "utf8");
    const attrs = /OTEL_RESOURCE_ATTRIBUTES=(.*)/.exec(text)?.[1] ?? "";
    for (const k of ["service.namespace=", "rubato.repo=", "rubato.issue=", "rubato.branch=", "rubato.node="]) {
      if (!attrs.includes(k)) {
        checks.problem("session-telemetry", `${f}: OTEL_RESOURCE_ATTRIBUTES lacks ${k} (${attrs})`);
      }
    }
    if (!text.includes("CLAUDE_CODE_ENABLE_TELEMETRY=1") || !text.includes("OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf")) {
      checks.problem("session-telemetry", `${f}: telemetry env not set for the session`);
    }
    if (!/HOOK Stop exit=0/.test(text)) {
      checks.problem("hooks", `${f}: Stop hook did not run`);
    }
  }
  // An agent's question, end to end (ADR 0093): asked with the mcp.json its launch got, answered
  // by its owner in Rubato, and typed into its session once.
  {
    const servers = mcpServers();
    const server = servers[0] ?? fail("no launch has an mcp.json");
    const question = "Does the consumer cache a token's answer?";
    const call = (id: number, name: string, args: object, to: McpServer = server) => mcpCall(to, id, name, args);
    // Three launches in a row: each session is known to the companion that started it.
    for (const s of servers) {
      checks.reach("agent-question", 1);
      const assignment = await call(3, "get_assignment", {}, s);
      if (!assignment.includes("launched_at")) {
        checks.problem("agent-question", `a launched session is not known to its companion: ${assignment}`);
      }
    }
    const asked = await call(1, "ask_question", { question, options: ["Yes, for a minute", "No"] });
    type Topics = { topics: { id: string; text: string; launch_id?: string; waits_for?: string[]; passed_at?: string }[] };
    const find = async () => (await api<Topics>("GET", "/api/t/default/w/default/topics")).topics.find((t) => t.text === question);
    checks.reach("agent-question", 1);
    const topic = await waitFor("the agent's question on the server", 20_000, async () => (await find()) ?? null).catch(() => undefined);
    if (!topic?.launch_id) {
      checks.problem("agent-question", `the question never reached the server; the tool said ${asked}`);
    } else {
      if (topic.waits_for?.join() !== "m0x6A") {
        checks.problem("agent-question", `it waits for ${JSON.stringify(topic.waits_for)}, not the agent's owner`);
      }
      await api("POST", `/api/t/default/w/default/topics/${topic.id}`, { act: "answer", option: "No" });
      const said = () => globSync(standinGlob).flatMap((f) => readFileSync(f, "utf8").split("\n").filter((l) => l.startsWith("SAID ") && l.includes(question)));
      await waitFor("the answer in the session", 30_000, async () => said().length > 0).catch(() => undefined);
      // Long enough for a second delivery to show, had there been one.
      await new Promise((r) => setTimeout(r, 3_000));
      checks.reach("agent-question", 1);
      if (said().length !== 1 || !said()[0]!.includes("No")) {
        checks.problem("agent-question", `the session was told ${said().length} times: ${said().join(" | ")}`);
      }
      if (!(await find())?.passed_at) {
        checks.problem("agent-question", "the question is not marked as passed on");
      }
      // Sent when the answer was given, not on the next poll tick.
      const context = await call(2, "team_context", {});
      checks.reach("agent-question", 1);
      if (!context.includes(question)) {
        checks.problem("agent-question", `team_context does not hold the answer: ${context}`);
      }
      log(`agent's question: asked, answered, told ${said().length} time(s)`);
    }
  }

  // The context graph, end to end (ADR 0084, ADR 0086): the server built a source per
  // repository, announced them to the companion, the companion fetched each with its pairing
  // token and holds them in its state directory, and a session started by hand reads the copy
  // through the stdio bridge.
  {
    const want = ["repo/acme/auth", "repo/acme/pantry", "workspace/default/default", "team/default"];
    const status = () => execFileSync(BIN.companion, ["status", "--workspace", `${T}/workspace.yml`, "--state-dir", `${T}/state`], { env: { ...process.env, HOME: `${T}/home` }, encoding: "utf8" });
    await waitFor("the companion's copy of the context graph", 60_000, async () => want.every((s) => status().includes(`  ${s}`))).catch(() => undefined);
    const said = status();
    checks.reach("graph-copy", want.length);
    // What both sides logged about the graph, so a copy that never arrived says why.
    const logged = ["server", "companion"]
      .flatMap((name) => (existsSync(`${T}/${name}.log`) ? readFileSync(`${T}/${name}.log`, "utf8").split("\n") : []).filter((l) => /graph/i.test(l)).slice(-15).map((l) => `${name}| ${l}`))
      .join("\n");
    for (const source of want) {
      if (!said.includes(`  ${source}`)) {
        checks.problem("graph-copy", `rubato-companion status names no copy of ${source}:\n${said}\n${logged}`);
      }
    }
    // By hand: MCP over stdio, no launch id, no token in any config.
    const ask = [
      { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "0" } } },
      { jsonrpc: "2.0", method: "notifications/initialized" },
      { jsonrpc: "2.0", id: 2, method: "tools/list" },
      { jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "graph_status", arguments: {} } },
    ];
    const env: NodeJS.ProcessEnv = { ...process.env, HOME: `${T}/home` };
    delete env["RUBATO_LAUNCH_ID"];
    delete env["RUBATO_FORK_TURN"];
    const out = execFileSync(BIN.companion, ["mcp", "--state-dir", `${T}/state`], { input: ask.map((m) => JSON.stringify(m)).join("\n") + "\n", env, encoding: "utf8", cwd: T });
    const answers = out.trim().split("\n").map((l) => JSON.parse(l) as { id: number; result?: { tools?: { annotations?: { readOnlyHint?: boolean } }[]; content?: { text: string }[] } });
    const tools = answers.find((a) => a.id === 2)?.result?.tools ?? [];
    checks.reach("graph-copy", 1);
    if (tools.length !== 5 || tools.some((t) => t.annotations?.readOnlyHint !== true)) {
      checks.problem("graph-copy", `the bridge lists ${tools.length} tools, not five read-only ones`);
    }
    const text = answers.find((a) => a.id === 3)?.result?.content?.[0]?.text ?? "{}";
    const copy = JSON.parse(text) as { sources?: { source: string; behind: boolean | null; head_sha?: string }[] };
    checks.reach("graph-copy", 1);
    for (const source of want) {
      const s = copy.sources?.find((x) => x.source === source);
      if (!s) {
        checks.problem("graph-copy", `graph_status through the bridge names no ${source}: ${text}`);
      } else if (s.behind !== false) {
        checks.problem("graph-copy", `${source} is not known to be current (behind: ${String(s.behind)})`);
      } else if (source.startsWith("repo/") && !/^[0-9a-f]{40}$/.test(s.head_sha ?? "")) {
        checks.problem("graph-copy", `${source} names no head: ${JSON.stringify(s)}`);
      }
    }
    log(`context graph: the copy holds ${copy.sources?.length ?? 0} sources; the bridge lists ${tools.length} tools`);
  }

  // The plans that came back pass the plan check against the team map.
  const plans = globSync(`${T}/repos/*-worktrees/**/docs/plans/*.md`);
  checks.reach("plans", plans.length);
  const check = spawn("node", ["--experimental-strip-types", `${ROOT}/actions/plan-check/src/cli.ts`, "--map", `${T}/map/system-map.yml`, ...plans.flatMap((p) => ["--plans", p])], { encoding: "utf8" } as never);
  const checkOut = await new Promise<{ code: number | null; out: string }>((ok) => {
    let out = "";
    check.stdout?.on("data", (d) => (out += d));
    check.stderr?.on("data", (d) => (out += d));
    check.on("exit", (code) => ok({ code, out }));
  });
  const summary = checkOut.out.trim().split("\n").pop() ?? "";
  log(`plan check: ${summary}`);
  if (checkOut.code !== 0 || !summary.includes("checked 3 plan(s)")) {
    checks.problem("plans", `plan check over the pushed plans failed: ${checkOut.out}`);
  }
  await approvals({ api, overview, companion, startCompanion, pantry });

  // OTLP: both binaries exported, and the names are ours. Every metric recorded on the happy
  // path, per binary (failure-only counters are left out on purpose: events.dropped,
  // map.load_failures, plan.parse_failures). A name missing here is a dropped recording site.
  const expectedMetrics: Record<string, string[]> = {
    "rubato-server": [
      "rubato.sessions.by_state",
      "rubato.companion.heartbeat",
      "rubato.ws.clients",
      "rubato.map.loaded",
      "rubato.map.loaded_at",
      "rubato.github.rate_limit.remaining",
      "rubato.github.rate_limit.limit",
      "rubato.issues.by_state",
      "rubato.seam.open_plans",
      "rubato.plan.unknown_id_count",
      "rubato.poll.ticks",
      // Issue #48: recorded on every poll tick, zeros included.
      "rubato.backlog.listed_at",
      "rubato.backlog.issues",
      "rubato.github.repos_uncovered",
      "rubato.queue.depth",
      "rubato.map.draft.ops",
      "rubato.map.proposal.state_since",
    ],
    // ADR 0070: each launch result is counted, by outcome.
    "rubato-companion": ["rubato.companion.heartbeat", "rubato.hook.forwarded", "rubato.sessions.discovered", "rubato.launches"],
  };
  // Issue #43: names that must not show up. Sessions by state is the server's alone (a copy from
  // the companion made every sum count each session twice), and no companion metric carries the
  // session id (one series per session; it is on the rubato.hook.forward span).
  const forbiddenInMetrics: Record<string, string[]> = { "rubato-companion": ["rubato.sessions.by_state", "rubato.session_id"] };
  // The attribute keys the alerts and panels group by, in each binary's metrics bodies, and the
  // span names in the companion's traces bodies. (The companion id is also on the heartbeat, so
  // its place on the other metrics is proved by the companion's in-memory metric tests.)
  const expectedAttributeKeys: Record<string, string[]> = {
    "rubato-server": ["rubato.issue.state"],
    "rubato-companion": ["rubato.companion_id", "rubato.session.source", "rubato.outcome"],
  };
  const expectedSpans: Record<string, string[]> = {
    "rubato-companion": ["rubato.hook.forward", "rubato.reconcile", "rubato.envelope.send"],
    "rubato-server": ["rubato.inbound_event"],
  };
  const expectations: { what: string; expected: Record<string, string[]>; seen: Map<string, Set<string>> }[] = [
    { what: "metric names", expected: expectedMetrics, seen: otlp.metrics },
    { what: "attribute keys", expected: expectedAttributeKeys, seen: otlp.metrics },
    { what: "span names", expected: expectedSpans, seen: otlp.traces },
  ];
  const missing = () =>
    expectations.flatMap(({ what, expected, seen }) =>
      Object.entries(expected).flatMap(([service, names]) => names.filter((n) => !seen.get(service)?.has(n)).map((n) => `${service}: ${n} (${what})`)),
    );
  await waitFor("OTLP metrics and traces from both binaries", 30_000, async () => missing().length === 0 && (otlp.posts.get("/v1/traces") ?? 0) > 0).catch((e) =>
    checks.problem("otlp", `${String(e)}; not seen: ${missing().join(", ") || "none"}`),
  );
  checks.reach("otlp", expectations.reduce((n, e) => n + Object.values(e.expected).flat().length, 0));
  checks.reach("otlp-forbidden", Object.values(forbiddenInMetrics).flat().length);
  for (const [service, names] of Object.entries(forbiddenInMetrics)) {
    const seen = names.filter((n) => otlp.metrics.get(service)?.has(n));
    log(`otlp ${service}: checked ${names.length} name(s) that must not appear in metrics, saw ${seen.length}`);
    for (const n of seen) checks.problem("otlp-forbidden", `${service} exported ${n} in its metrics (#43)`);
  }
  for (const { what, expected, seen } of expectations) {
    for (const [service, names] of Object.entries(expected)) {
      log(`otlp ${service}: saw ${names.filter((n) => seen.get(service)?.has(n)).length}/${names.length} ${what}`);
    }
  }
  // ADR 0081: an envelope's send and its handling are one trace, the server span the child of
  // the companion's client span. This is the pair a service graph draws companion-server from.
  const calls = () =>
    callPairs(otlp.spans, { service: "rubato-companion", name: "rubato.envelope.send" }, { service: "rubato-server", name: "rubato.inbound_event" });
  await waitFor("a companion send span with the server's inbound span as its child", 30_000, async () => calls().length > 0).catch((e) =>
    checks.problem("trace-link", `${String(e)}; decoded ${otlp.spans.length} span(s)`),
  );
  for (const e of otlp.unread) checks.problem("trace-link", `a /v1/traces body could not be read: ${e}`);
  checks.reach("trace-link", otlp.spans.length);
  log(`otlp traces: decoded ${otlp.spans.length} span(s); ${calls().length} companion-to-server call(s) in one trace`);
  // ADR 0082: what the browser does, done here: a call with a traceparent, then that call's
  // client span posted to the relay. The receiver must see both, the server's under the web's.
  const traceId = randomBytes(16).toString("hex");
  const spanId = randomBytes(8).toString("hex");
  const startNanos = (BigInt(Date.now()) * 1_000_000n).toString();
  const call = await fetch(`${url}/api/t/default/w/default/overview`, { headers: { traceparent: `00-${traceId}-${spanId}-01` } });
  const endNanos = (BigInt(Date.now()) * 1_000_000n).toString();
  const relay = await fetch(`${url}/api/telemetry/traces`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      resourceSpans: [
        {
          resource: { attributes: [{ key: "service.name", value: { stringValue: "web" } }] },
          scopeSpans: [
            {
              spans: [
                {
                  traceId,
                  spanId,
                  name: "GET /api/t/{tenant}/w/{ws}/overview",
                  kind: 3,
                  startTimeUnixNano: startNanos,
                  endTimeUnixNano: endNanos,
                  attributes: [
                    { key: "http.request.method", value: { stringValue: "GET" } },
                    { key: "url.path", value: { stringValue: "/api/t/{tenant}/w/{ws}/overview" } },
                    { key: "http.response.status_code", value: { intValue: String(call.status) } },
                  ],
                  status: { code: 0 },
                },
              ],
            },
          ],
        },
      ],
    }),
  });
  if (relay.status !== 202) checks.problem("web-trace-link", `the relay answered ${relay.status}, not 202`);
  const webCalls = () => callPairs(otlp.spans, { service: "web", name: "GET /api/t/{tenant}/w/{ws}/overview" }, { service: "rubato-server", name: "rubato.http.request" }).filter((p) => p.client.traceId === traceId);
  await waitFor("the web's relayed span with the server's request span as its child", 30_000, async () => webCalls().length > 0).catch((e) =>
    checks.problem("web-trace-link", `${String(e)}; decoded ${otlp.spans.filter((s) => s.service === "web").length} web span(s)`),
  );
  checks.reach("web-trace-link", otlp.spans.filter((s) => s.traceId === traceId).length);
  log(`otlp traces: ${webCalls().length} web-to-server call(s) in one trace, relayed by the server`);
  log(`otlp receiver: ${[...otlp.posts.entries()].map(([p, n]) => `${p}×${n}`).join(", ")}; rubato names: ${otlp.names.size}`);

  console.log("\n=== Rubato v0 end to end ===");
  for (const [k, v] of seen) {
    console.log(`${k.padEnd(16)} ${v.join(" → ")}`);
  }
  console.log(`findings: ${final.findings.map((f) => f.kind + (f.seam ? ` on ${f.seam}` : "")).join("; ") || "none"}`);
  console.log(`sessions with spend: ${final.issues.flatMap((i) => i.sessions ?? []).filter((s) => (s.spend_usd ?? 0) > 0).length}`);
  console.log(`checked: ${issues.length} issues, ${standinLogs.length} launched sessions, ${plans.length} plans, ${otlp.names.size} rubato.* telemetry names`);
  const problems = checks.all();
  if (problems.length) {
    console.log(`\n${problems.length} problem(s):`);
    for (const p of problems) {
      console.log(`  - ${p}`);
    }
    // What on-call needs to tell a hook that never ran from one that ran and was refused.
    for (const f of standinLogs) {
      const lines = readFileSync(f, "utf8").split("\n").filter((l) => /^(HOOK|DONE|ERROR)/.test(l));
      console.log(`--- ${f}\n${lines.join("\n")}`);
    }
    for (const name of ["server", "companion", "companion-with-skill"]) {
      const p = `${T}/${name}.log`;
      if (existsSync(p)) {
        console.log(`--- ${name}.log (tail)\n${readFileSync(p, "utf8").split("\n").slice(-60).join("\n")}`);
      }
    }
    process.exitCode = 1;
  } else {
    console.log("\nall checks passed");
  }
}

/**
 * A plan approved in Rubato, to its branch (ADR 0054, ADR 0055, #405), with the real server,
 * companion, tmux and `plan.ts handoff` of the installed skill. Three ways a session meets it:
 * it drafted the plan and is there when it is approved; it is started after a plan was approved
 * with nobody there (as on #315, where the new session improved the plan and voided the
 * approval); and it is started when the plan is handed off already.
 */
async function approvals(o: {
  api: <R>(method: string, path: string, body?: unknown) => Promise<R>;
  overview: () => Promise<Overview>;
  companion: ChildProcess;
  startCompanion: (name: string) => ChildProcess;
  pantry: { clone: string; bare: string };
}) {
  const WS = "/api/t/default/w/default";
  const repo = "acme/pantry";
  const attempt = async (key: CheckKey, run: () => Promise<void>) => {
    checks.reach(key, 1);
    await run().catch((e) => checks.problem(key, e instanceof Error ? e.message : String(e)));
  };

  /** Close the terminal of the session on `branch`. */
  const closeTerminal = (branch: string) => {
    const env = { TMUX_TMPDIR: `${T}/tmux`, TMUX: "" };
    const name = sh(T, "tmux", ["list-sessions", "-F", "#{session_name}"], env).split("\n").find((s) => s.includes(branch.replaceAll("/", "-"))) ?? fail(`no tmux session for ${branch}`);
    sh(T, "tmux", ["kill-session", "-t", `=${name}`], env);
  };
  const drafted = "issue/3-basket-total";
  const parked = "issue/2-login-header";
  closeTerminal(parked);

  // The developer installs the skill and restarts the companion, which now says it can hand off.
  const skill = `${T}/home/.claude/skills/rubato`;
  sh(ROOT, "node", ["--experimental-strip-types", "skills/rubato/scripts/install.ts", "--to", skill, "--no-npm"]);
  symlinkSync(`${ROOT}/skills/rubato/node_modules`, `${skill}/node_modules`);
  const gone = new Promise((r) => o.companion.once("exit", r));
  o.companion.kill("SIGTERM");
  await gone;
  await waitFor("the companion gone", 20_000, async () => (await o.overview()).companions.every((c) => !c.connected));
  o.startCompanion("companion-with-skill");
  await waitFor("the companion back with the skill", 20_000, async () => (await o.overview()).companions.some((c) => c.connected));

  const of = async (number: number) => (await o.overview()).issues.find((i) => i.issue.repo === repo && i.issue.number === number);
  const launch = async (number: number, extra: object) => (await o.api<{ command: { branch: string; planning?: string; prompt: string } }>("POST", `${WS}/launch`, { issue: { repo, number }, ...extra })).command;
  const planOn = (branch: string, number: number) => git(o.pantry.bare, "show", `${branch}:docs/plans/${number}.md`);
  const logOf = (branch: string) => readFileSync(globSync(`${T}/repos/pantry-worktrees/${branch}/.claude-standin.log`)[0] ?? fail(`no stand-in log for ${branch}`), "utf8");
  /** Approve the draft's newest revision, once its session has settled. */
  const approve = (number: number, branch: string) =>
    waitFor(`${repo}#${number} approved`, 30_000, async () => {
      const draft = (await of(number))?.draft;
      return draft?.branch === branch && (await o.api<{ approval_id: string; plan_sha: string }>("POST", `${WS}/plans/drafts/approve`, { repo, number, branch, plan_sha: draft.plan_sha, summary: "" }));
    });
  /** The approval on its branch: one commit that names it, and the record in the plan. */
  const handedOff = async (number: number, branch: string, a: { approval_id: string; plan_sha: string }) => {
    const commits = () => git(o.pantry.bare, "log", branch, "-F", `--grep=Rubato-Approval: ${a.approval_id}`, "--format=%s").split("\n").filter(Boolean);
    const reported = () => logOf(branch).split("\n").filter((l) => l.startsWith("HANDOFF "));
    await waitFor(`the handoff of ${repo}#${number}`, 45_000, async () => reported().length > 0);
    if (!reported()[0]!.includes('"outcome":"committed"')) {
      fail(`the handoff did not commit: ${reported()[0]}`);
    }
    if (commits().join() !== `Plan #${number} approved`) {
      fail(`expected one commit "Plan #${number} approved" on ${branch}, got ${JSON.stringify(commits())}`);
    }
    for (const line of ['approved_by: "m0x6A"', `approved_sha: "${a.plan_sha}"`]) {
      if (!planOn(branch, number).includes(line)) {
        fail(`the plan on ${branch} lacks ${line}`);
      }
    }
    // Rubato reads the record on the branch as its own. The approver has no GitHub token here,
    // so the link comment waits for them, which it does only for a plan that matches.
    await waitFor(`Rubato to read the approval of #${number} on its branch`, 20_000, async () => (await o.overview()).findings.some((f) => f.kind === "link_waiting_for_approver" && f.issue?.number === number));
  };
  /** Rubato shows no session of the issue any more: the companion lists the panes every 30 s,
   *  and whenever a session is started. */
  const sessionEnded = async (number: number, branch: string) => {
    let seen: unknown = [];
    await waitFor(`the session on ${branch} ended`, 40_000, async () => {
      const sessions = (await of(number))?.sessions ?? [];
      seen = sessions;
      return sessions.every((s) => s.status === "ended");
    }).catch((e) => fail(`${e instanceof Error ? e.message : String(e)}; Rubato shows ${JSON.stringify(seen)}`));
  };

  await attempt("approval", async () => {
    await o.api("POST", `${WS}/pins`, { issue: { repo, number: 3 }, target: { kind: "node", id: "pantry-web" } });
    const c = await launch(3, { slug: "basket-total" });
    if (c.planning !== "rubato") {
      fail(`the session plans in ${c.planning ?? "git"}, not in Rubato`);
    }
    await handedOff(3, drafted, await approve(3, drafted));
    log(`approval: ${repo}#3 approved with its session there, handed off in one commit`);
  });

  await attempt("approval-parked", async () => {
    closeTerminal(drafted); // for the last check
    await sessionEnded(2, parked);
    const a = await approve(2, parked);
    const c = await launch(2, { branch: parked });
    if (!c.prompt.includes("already approved")) {
      fail(`the session is not told that its plan is approved: ${c.prompt}`);
    }
    await handedOff(2, parked, a);
    log(`approval: ${repo}#2 approved with no session, handed off by the next one`);
  });

  await attempt("approval-build", async () => {
    const before = planOn(drafted, 3);
    await sessionEnded(3, drafted);
    const c = await launch(3, { branch: drafted });
    if (!c.prompt.includes("Do not plan again") || c.prompt.includes("write the plan")) {
      fail(`the session is not told to build: ${c.prompt}`);
    }
    await waitFor("the building session's first turn", 30_000, async () => logOf(drafted).includes("LEFT "));
    const file = readFileSync(`${T}/repos/pantry-worktrees/${drafted}/docs/plans/3.md`, "utf8").trim();
    if (file !== before || planOn(drafted, 3) !== before) {
      fail("the approved plan was changed");
    }
    log(`approval: a second session on ${repo}#3 is told to build`);
  });
}

function writeResults(stopped?: string) {
  const results = checks.results(stopped);
  mkdirSync(dirname(RESULTS), { recursive: true });
  writeFileSync(RESULTS, `${JSON.stringify(results, null, 2)}\n`);
  const failed = results.tests.filter((t) => t.status === "failed").length;
  console.log(`checks: ${results.tests.length - failed}/${results.tests.length} passed; results in ${RESULTS}`);
  if (failed) {
    process.exitCode = 1;
  }
}

function cleanup() {
  for (const c of children) {
    c.kill("SIGTERM");
  }
  try {
    execFileSync("tmux", ["kill-server"], { env: { ...process.env, TMUX_TMPDIR: `${T}/tmux`, TMUX: "" }, stdio: "ignore" });
  } catch {
    // no server
  }
  if (!process.env["KEEP"]) {
    rmSync(T, { recursive: true, force: true });
  } else {
    console.log(`kept ${T}`);
  }
}

let stopped: string | undefined;
main()
  .catch((e) => {
    console.error(`e2e failed: ${e instanceof Error ? e.message : e}`);
    stopped = e instanceof Error ? e.message : String(e);
    for (const name of ["server", "companion", "companion-with-skill", "pair"]) {
      const p = `${T}/${name}.log`;
      if (existsSync(p)) {
        console.error(`--- ${name}.log (tail)\n${readFileSync(p, "utf8").split("\n").slice(-25).join("\n")}`);
      }
    }
    process.exitCode = 1;
  })
  .finally(() => {
    writeResults(stopped);
    cleanup();
    setTimeout(() => process.exit(), 200);
  });
