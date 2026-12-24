/**
 * The promtool rule tests catch what they claim to: each mutant below breaks one alert rule the
 * way a careless edit would, and `promtool test rules` must fail on exactly the case named.
 * Run with `pnpm observability:rules`. Needs promtool (`PROMTOOL`, or `promtool` on PATH) and
 * fails without it: a check that skips itself is silent. CI runs it after installing promtool.
 */
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const rulesPath = resolve(here, "alerts/rubato.rules.yml");
const testsPath = resolve(here, "alerts/tests/rubato.test.yml");
const promtool = process.env.PROMTOOL ?? "promtool";

type Mutant = {
  /** What the rule test case is there to prove. */
  why: string;
  from: string;
  to: string;
  /** The failure promtool must report: alert name and evaluation time of the catching case. */
  caughtBy: string;
};

const mutants: Mutant[] = [
  {
    why: "#26 S5: a working gauge back at 0 clears SessionWorkingNoHooks",
    from: 'sum by (rubato_companion_id) (rubato_sessions_by_state{rubato_session_state="working"}) > 0',
    to: 'sum by (rubato_companion_id) (rubato_sessions_by_state{rubato_session_state="working"})',
    caughtBy: "alertname: SessionWorkingNoHooks, time: 10m",
  },
  {
    why: "#104: a report at 300 s is not stale; the bar is 600 s",
    from: "max by (rubato_tenant, rubato_workspace) (rubato_traffic_report_age) > 600",
    to: "max by (rubato_tenant, rubato_workspace) (rubato_traffic_report_age) > 200",
    caughtBy: "alertname: TrafficReportStale, time: 3m",
  },
  {
    why: "#189: a stale workspace fires alone, not folded into the server's max",
    from: "max by (rubato_tenant, rubato_workspace) (rubato_traffic_report_age) > 600",
    to: "max(rubato_traffic_report_age) > 600",
    caughtBy: "alertname: TrafficReportStale, time: 8m",
  },
  {
    why: "#322: a context graph source is stale past three intervals, not past four",
    from: "> on () group_left () (3 * max(rubato_graph_regen_interval))",
    to: "> on () group_left () (4 * max(rubato_graph_regen_interval))",
    caughtBy: "alertname: ContextGraphStale, time: 8m",
  },
  {
    why: "#322: the bar follows the configured interval; it is not the default's 2700 s",
    from: "> on () group_left () (3 * max(rubato_graph_regen_interval))",
    to: "> 2700",
    caughtBy: "alertname: ContextGraphStale, time: 8m",
  },
  {
    why: "#322: a stale source fires alone, not folded into the server's max",
    from: "max by (rubato_graph_source) (rubato_graph_source_age)",
    to: "max(rubato_graph_source_age)",
    caughtBy: "alertname: ContextGraphStale, time: 8m",
  },
  {
    why: "#322: a companion's stale copy fires alone, not folded into every companion's max",
    from: "max by (rubato_companion_id) (rubato_graph_copy_behind)",
    to: "max(rubato_graph_copy_behind)",
    caughtBy: "alertname: ContextGraphCopyBehind, time: 8m",
  },
  {
    why: "#322: without the server's interval series ContextGraphCopyBehind falls back to 900 s, never silent",
    from: "(3 * (max(rubato_graph_regen_interval) or vector(900)))",
    to: "(3 * max(rubato_graph_regen_interval))",
    caughtBy: "alertname: ContextGraphCopyBehind, time: 8m",
  },
  {
    why: "#105: without the threshold series CompanionSilent falls back to 600 s, never silent",
    from: " or vector(600)",
    to: "",
    caughtBy: "alertname: CompanionSilent, time: 11m",
  },
  {
    why: "#122: a message is stuck past 600 s, not past 200 s",
    from: "max(rubato_session_messages_oldest_idle_queued_seconds) > 600",
    to: "max(rubato_session_messages_oldest_idle_queued_seconds) > 200",
    caughtBy: "alertname: SessionMessageStuck, time: 14m",
  },
  {
    why: "#122: a handoff gets 30 minutes before ApprovalNoHandoff pages",
    from: "max(rubato_plans_handoff_overdue) > 0\n        for: 30m",
    to: "max(rubato_plans_handoff_overdue) > 0\n        for: 5m",
    caughtBy: "alertname: ApprovalNoHandoff, time: 30m",
  },
  {
    why: "#122: the link comment gets 30 minutes before HandoffNoLinkComment pages",
    from: "max(rubato_plans_link_comment_missing) > 0\n        for: 30m",
    to: "max(rubato_plans_link_comment_missing) > 0\n        for: 5m",
    caughtBy: "alertname: HandoffNoLinkComment, time: 30m",
  },
  {
    why: "#122: a mismatched record holds for 5 minutes before ApprovalRecordMismatch fires",
    from: "max(rubato_plans_approval_record_mismatch) > 0\n        for: 5m",
    to: "max(rubato_plans_approval_record_mismatch) > 0\n        for: 0m",
    caughtBy: "alertname: ApprovalRecordMismatch, time: 6m",
  },
  {
    why: "#138: stops and cap kills are events of their own; HeadlessTurnsKilled pages only on a bound or a restart",
    from: 'rubato_reason=~"timeout|quiet|companion_restarted"',
    to: 'rubato_reason=~".+"',
    caughtBy: "alertname: HeadlessTurnsKilled, time: 4m",
  },
  {
    why: "#400: a question may wait an afternoon; AgentQuestionWaiting is past four hours, not two",
    from: "max(rubato_topics_oldest_agent_question) > 14400",
    to: "max(rubato_topics_oldest_agent_question) > 7200",
    caughtBy: "alertname: AgentQuestionWaiting, time: 20m",
  },
  {
    why: "#345: only a refusal for another tenant's repository is TenantCrossAccess; an unknown tenant is not",
    from: 'rubato_web_rejected_total{rubato_reason="other_tenant"}',
    to: 'rubato_web_rejected_total{rubato_reason=~".+"}',
    caughtBy: "alertname: TenantCrossAccess, time: 5m",
  },
  {
    why: "#345: an outbox draining after a removal is not CompanionRefusedNotMember; the bar is five",
    from: 'rubato_companion_refused_total{rubato_reason="not_member"}[30m])) > 5',
    to: 'rubato_companion_refused_total{rubato_reason="not_member"}[30m])) > 0',
    caughtBy: "alertname: CompanionRefusedNotMember, time: 10m",
  },
  {
    why: "#345: a suspension must last 15 minutes before InstallationSuspended fires",
    from: "max(rubato_github_installations_suspended) > 0\n        for: 15m",
    to: "max(rubato_github_installations_suspended) > 0\n        for: 0m",
    caughtBy: "alertname: InstallationSuspended, time: 15m",
  },
  {
    why: "#345: RateLimited is per route; refusals spread over routes do not add up to one alert",
    from: 'sum by (rubato_route) (increase(rubato_web_rejected_total{rubato_reason="rate_limited"}[10m])) > 50',
    to: 'sum(increase(rubato_web_rejected_total{rubato_reason="rate_limited"}[10m])) > 50',
    caughtBy: "alertname: RateLimited, time: 10m",
  },
  {
    why: "#345: ContextGraphSourcesCut counts cut lists, not sources cut by their own caps",
    from: "sum(increase(rubato_graph_sources_truncated_total[1h])) > 0",
    to: "sum(increase(rubato_graph_truncated_total[1h])) > 0",
    caughtBy: "alertname: ContextGraphSourcesCut, time: 1h",
  },
];

/** Run the committed rule tests against `rules`, in a scratch copy of the alerts folder. */
function run(rules: string): { status: number | null; out: string; error?: Error } {
  const dir = mkdtempSync(join(tmpdir(), "rubato-rules-"));
  try {
    mkdirSync(join(dir, "tests"));
    writeFileSync(join(dir, "rubato.rules.yml"), rules);
    copyFileSync(testsPath, join(dir, "tests/rubato.test.yml"));
    const r = spawnSync(promtool, ["test", "rules", join(dir, "tests/rubato.test.yml")], { encoding: "utf8" });
    return { status: r.status, out: `${r.stdout ?? ""}${r.stderr ?? ""}`, error: r.error };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("each rule mutant is caught by the rule test case written for it", () => {
  const rules = readFileSync(rulesPath, "utf8");
  const baseline = run(rules);
  if (baseline.error) assert.fail(`promtool not found (${promtool}); set PROMTOOL: ${baseline.error.message}`);
  assert.equal(baseline.status, 0, `the committed rules pass their tests:\n${baseline.out}`);

  for (const m of mutants) {
    assert.equal(rules.split(m.from).length, 2, `mutant "${m.why}": the text to change appears once`);
    const r = run(rules.replace(m.from, m.to));
    assert.notEqual(r.status, 0, `mutant "${m.why}" passed the rule tests`);
    // promtool prints `FAILED:` once per file and one `alertname: …, time: …,` line per
    // failing evaluation, so the case lines are what to count.
    const failed = [...r.out.matchAll(/^\s+(alertname: \S+, time: \S+),/gm)].map((x) => x[1]);
    assert.deepEqual(failed, [m.caughtBy], `mutant "${m.why}" should fail its own case only:\n${r.out}`);
  }
  console.log(`promtool caught ${mutants.length}/${mutants.length} rule mutants`);
});
