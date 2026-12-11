// M5 — the local model judges what the owner said in later calls (docs/features/core/core-evidence-proposals.md,
// `inst-collect-speech`; story `cpt-noter-seq-core-evidence-close`: weaker matches only ever become a proposal).
// The real core's evidence job asks the scripted local model (harness.speech_*) and keeps the cited span.
import type { JobRunRow } from "../../src/core/bindings";
import { ok } from "../support/results";
import type { Scenario } from "../support/scenario";
import { idle } from "../support/world-presets";
import { expect, given, test } from "./support/fixtures";
import { HOME, LATER, SAID, SAID_TEXT, speechCandidate } from "./support/speech-world";

/** The starting world and the model's answers; false on the fake core, which has no local model. */
async function start(s: Scenario, answers: Parameters<Scenario["speechJudge"]>[0]): Promise<boolean> {
  await given(s, idle, speechCandidate);
  return s.speechJudge(answers);
}

/** Runs the evidence collection job and waits for its run to end. */
async function collect(s: Scenario): Promise<JobRunRow> {
  const settings = s.core("settings");
  const job = async () => ok(await settings.jobsList({})).jobs.find((j) => j.kind === "evidence_collection")!;
  const accepted = ok(await settings.jobRunNow({ job_id: (await job()).id }));
  const ended = ["succeeded", "failed", "cancelled"];
  await expect
    .poll(async () => {
      const run = (await job()).last_run;
      return run?.id === accepted.job_run_id && ended.includes(run.status);
    })
    .toBe(true);
  return (await job()).last_run!;
}

const count = (run: JobRunRow, label: string) => run.counts.find((c) => c.label === label)?.n ?? 0;
const proposalFor = async (s: Scenario) => ok(await s.core("main").proposalsList({ kinds: [], page: {} })).rows.find((p) => p.target.id === HOME);
const itemStatus = async (s: Scenario) => ok(await s.core("main").itemGet({ item_id: HOME })).item.status;

test.describe("cpt-noter-seq-core-evidence-close — speech evidence", () => {
  test("a yes that cites the owner's line proposes closing the item with the span and quote, and the item stays open", async ({ scenario }) => {
    if (!(await start(scenario, [{ segment_ids: [SAID], reason: "Dmitri says the refactor shipped." }]))) return;
    const run = await collect(scenario);
    expect(run.status).toBe("succeeded");
    const p = await proposalFor(scenario);
    expect(p, "a proposal for the item").toBeDefined();
    expect(p).toMatchObject({ kind: "close_item", confidence: "low" });
    expect(p!.evidence[0]).toMatchObject({ source: "call", summary: expect.stringContaining(SAID_TEXT), span: { call_id: LATER, t0_ms: 12000, t1_ms: 20000 } });
    expect(await itemStatus(scenario)).toBe("open"); // a speech match is never an automatic close
    expect(count(run, "speech_skipped")).toBe(0);
  });

  test("a no verdict proposes nothing", async ({ scenario }) => {
    if (!(await start(scenario, [{ judgement: "no", reason: "Nothing about it.", evidence_segment_ids: [SAID] }]))) return;
    expect((await collect(scenario)).status).toBe("succeeded");
    expect(await proposalFor(scenario)).toBeUndefined();
    expect(await itemStatus(scenario)).toBe("open");
  });

  test("an unsure verdict proposes nothing", async ({ scenario }) => {
    if (!(await start(scenario, [{ judgement: "unsure", confidence: 0.3, evidence_segment_ids: [SAID] }]))) return;
    expect((await collect(scenario)).status).toBe("succeeded");
    expect(await proposalFor(scenario)).toBeUndefined();
  });

  test("a refused run skips the item: the job still succeeds and counts it", async ({ scenario }) => {
    if (!(await start(scenario, [{ refuse: true }]))) return;
    const run = await collect(scenario);
    expect(run.status).toBe("succeeded");
    expect(count(run, "speech_skipped")).toBe(1);
    expect(await proposalFor(scenario)).toBeUndefined();
  });

  test("the model sees only the item and the owner's lines, and nothing leaves the Mac", async ({ scenario }) => {
    if (!(await start(scenario, [{ segment_ids: [SAID] }]))) return;
    await collect(scenario);
    const packets = (await scenario.speechPackets())!.filter((p) => p.skill === "reconcile");
    expect(packets).toHaveLength(1);
    expect(packets[0]!.items.map((i) => i.id)).toEqual([HOME, SAID]);
    // The gate logs what leaves the Mac; a local run is not among it.
    const rows = ok(await scenario.core("settings").auditList({ call_id: LATER, page: {} })).rows;
    expect(rows).toEqual([]);
  });
});
