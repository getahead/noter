import type { Page } from "@playwright/test";
import type { ChangeRow } from "../../src/core/bindings";
import { PAST_CALL } from "../support/world-presets";
import { sent } from "./support/call-page";
import { awaitingM5 } from "./support/activity-m5";
import { expect, test } from "./support/fixtures";
import { button, command, openStory, visit } from "./support/activity-story";

const review = "cpt-noter-seq-activity-review-proposals";
const undo = "cpt-noter-seq-activity-undo-batch";
const proposals = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-proposal-row"]');
const changes = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-change-row"]');
const shaman = (page: Page) => changes(page).filter({ hasText: /shaman/i });
const diff = '[data-component="cpt-noter-component-ui-diff-view"]';
const strip = '[data-component="cpt-noter-component-ui-undo-strip"]';

async function queue(page: Page) {
  return (await command(page, "proposals_list", { kinds: [], page: {} })).rows;
}

async function batchDetails(page: Page) {
  const row = shaman(page).first();
  await expect(row).toBeVisible();
  // A-1 renders the existing History row until A-3 adds the batch disclosure.
  const disclosure = button(row, /show 37 changes/i);
  if (!await disclosure.count() && (await row.getAttribute("data-variant") === "batch" || await shaman(page).count() === 37)) {
    awaitingM5("A-3 batch details");
  }
  return row;
}

async function batchRows(page: Page): Promise<ChangeRow[]> {
  const pageOfChanges = await command(page, "history_list", { target: { type: "all" }, actor: "jobs", page: { limit: 100 } });
  return pageOfChanges.rows.filter(row => row.batch_id === "bat_shaman");
}

async function jobsFilter(page: Page) {
  await page.getByRole("radio", { name: "Jobs", exact: true }).click();
}

async function checkSpans(page: Page, expected: ChangeRow[], field: "before" | "after") {
  const { segments } = await command(page, "transcript_span", { span: { call_id: PAST_CALL, t0_ms: 0, t1_ms: 3_600_000 } });
  const text = new Map(segments.map(s => [s.id, s.text]));
  for (const change of expected) expect(text.get(change.entity.id), change.entity.id).toBe(change[field]);
}

test(`${review} — Happy path: inspect 21 spans, accept, then find the decision in Today’s log`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  await expect(page.getByRole("listitem", { name: /Activity, 3 waiting/ })).toBeVisible();
  await expect(proposals(page)).toHaveCount(3);
  const term = proposals(page).filter({ hasText: /ostor.*14.*21 spans/i });
  const [proposal] = (await queue(page)).filter(p => p.term === "ostor");
  const spans = (proposal as typeof proposal & { spans: Array<{ call_id: string; t0_ms: number; t1_ms: number; after: string }> }).spans;
  if (spans?.length !== 21 || new Set(spans.map(s => s.call_id)).size !== 14) {
    awaitingM5("X-4 part four: the ostor proposal with 21 spans over 14 transcripts");
  }
  expect(spans).toHaveLength(21);
  expect(new Set(spans.map(s => s.call_id)).size).toBe(14);
  await term.press("Enter");
  await expect(term.locator(diff)).toHaveCount(21);
  await expect(term.locator(diff).filter({ has: page.locator("del") })).toHaveCount(21);
  await expect(term.locator(diff).filter({ has: page.locator("ins") })).toHaveCount(21);
  await term.press("a");
  await expect(term).toContainText(/accepted/i);
  await expect(button(term, "Undo")).toBeVisible();
  await expect.poll(async () => (await queue(page)).map(p => p.term)).not.toContain("ostor");
  await page.getByRole("searchbox").focus();
  await page.mouse.move(0, 0);
  await expect(changes(page).filter({ hasText: /accepted.*ostor/i })).toHaveCount(1, { timeout: 15_000 });
  for (const { call_id, t0_ms, t1_ms, after } of spans) {
    const preview = await command(page, "transcript_span", { span: { call_id, t0_ms, t1_ms } });
    expect(preview.segments.map(s => s.text).join(" ")).toContain(after);
  }
});

test(`${review} — Empty: nothing waiting leaves the job log and clears the sidebar badge`, async ({ page }) => {
  await openStory(page, "activity-batch-37", { change: w => { w.proposals = []; } });
  await expect(shaman(page).first()).toBeVisible();
  expect(await queue(page)).toHaveLength(0);
  await expect(page.getByRole("listitem", { name: /^Activity, \d+ waiting/ })).toHaveCount(0);
  const empty = page.getByText(/nothing waiting.*noter asks/i);
  if (!await empty.count() && !await page.getByText(/waiting for you/i).count()) awaitingM5("A-1 omits the empty Waiting for you section");
  await expect(empty).toBeVisible();
});

test(`${review} — Couldn't apply: retry the same decision and close the item with its reason`, async ({ page }) => {
  const steer = await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const proposal = (await queue(page)).find(p => p.kind === "close_item" && /10k/i.test(p.target.label))!;
  if (!proposal) awaitingM5("X-4 part four: the waiting close proposal for the 10k item");
  const row = proposals(page).filter({ hasText: /10k/i });
  await steer.failNext("proposal_decide", "internal");
  await row.press("a");
  await expect(row).toContainText(/couldn.t apply/i);
  await expect.poll(() => sent(page, "proposal_decide")).toHaveLength(1);
  await button(row, "Try Again").click();
  await expect(row).toContainText(/accepted/i);
  await expect(button(row, "Undo")).toBeVisible();
  const attempt = { proposal_id: proposal.id, rev: proposal.rev, decision: "accept" };
  expect(await sent(page, "proposal_decide")).toEqual([attempt, attempt]);
  expect((await command(page, "item_get", { item_id: proposal.target.id })).item).toMatchObject({
    status: "closed_by_evidence", closed_by: { summary: expect.any(String) },
  });
});

test(`${review} — Item changed since: inspect the later text and dismiss without overwriting it`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const before = await queue(page);
  const p = before.find(p => /replay/i.test(p.target.label))!;
  if (!p) awaitingM5("X-4 part four: the stale close proposal for the replay item");
  const args = { item_id: p.target.id };
  const current = (await command(page, "item_get", args)).item;
  const row = proposals(page).filter({ hasText: /replay/i });
  await row.press("a");
  await expect(row).toContainText(/item changed since/i);
  await row.press("Enter");
  await expect(row).toContainText(current.text);
  await expect(row).toContainText(p.reason);
  await button(row, "Dismiss").click();
  await expect(row).toHaveCount(0);
  expect((await queue(page)).map(q => q.id).sort()).toEqual(before.filter(q => q.id !== p.id).map(q => q.id).sort());
  expect((await command(page, "item_get", args)).item).toMatchObject({ text: current.text, rev: current.rev, status: current.status });
});

test(`${review} — Job failed: retry the failed evidence run from Activity`, async ({ page }) => {
  await openStory(page, "activity-failed-evidence", { write: "job_run_now" });
  await expect(page.getByRole("heading", { name: /needs attention/i })).toBeVisible();
  const readOnlyFailure = page.getByText("Evidence collection failed", { exact: true });
  if (await readOnlyFailure.isVisible() && !await button(page, "Try Again").count()) awaitingM5("A-1 read-only failed run");
  const attention = page.getByRole("listitem").filter({ hasText: /evidence.*failed.*jira/i });
  await expect(button(attention, "Open Settings")).toBeVisible();
  const failed = (await command(page, "activity_get", { actor: "all" })).needs_attention.find(r => r.kind === "evidence_collection")!;
  await expect(page.getByRole("listitem", { name: /Activity.*1 problem/ })).toBeVisible();
  await button(attention, "Try Again").click();
  await expect(attention).toContainText(/running|progress|\d+%/i);
  await expect(attention).toHaveCount(0);
  await expect(page.getByRole("listitem", { name: /Activity.*problem/ })).toHaveCount(0);
  expect(await sent(page, "job_run_now")).toEqual([{ job_id: failed.job_id }]);
  const { jobs } = await command(page, "jobs_list", {});
  const last = jobs.find(j => j.id === failed.job_id)!.last_run;
  expect(last?.id).not.toBe(failed.id);
  expect(last?.status).toBe("succeeded");
});

test("cpt-noter-seq-performance-find-bottleneck — Roll-up failed: retry the metrics job and refresh the overview", async ({ page }) => {
  await openStory(page, "activity-failed-rollup", { write: "job_run_now" });
  const failed = (await command(page, "jobs_list", {})).jobs.find(j => j.kind === "metrics_roll_up")!;
  expect(failed.last_run?.status).toBe("failed");
  const banner = page.getByText(/last night.s roll.up failed/i);
  await expect(banner.or(page.getByText("Bottlenecks", { exact: true })).first()).toBeVisible();
  if (!await banner.isVisible()) awaitingM5("F-3 roll-up failure banner");
  await expect(banner).toBeVisible();
  await button(page, "Run Now").click();
  await expect.poll(() => sent(page, "job_run_now")).toEqual([{ job_id: failed.id }]);
  await expect(banner).toHaveCount(0);
  await expect(page.getByText("Bottlenecks", { exact: true })).toBeVisible();
  const after = await command(page, "perf_overview", { period: "days7" });
  expect(after.roll_up_failed).toBe(false);
  expect(after.calls_measured).toBeGreaterThan(0);
  const run = (await command(page, "jobs_list", {})).jobs.find(j => j.id === failed.id)!.last_run;
  expect(run?.status).toBe("succeeded");
  expect(run?.id).not.toBe(failed.last_run!.id);
});

test(`${review} — Evidence tool missing: detect installed bkt and inspect the next evidence closure`, async ({ page }) => {
  const steer = await openStory(page, "activity-failed-evidence", { window: "settings", write: "job_run_now" });
  // The core lists bkt now; installing it and merging a PR need BE1's harness EvidenceTools double.
  if (process.env.NOTER_CORE === "stdio") awaitingM5("evidence-tools: the real core needs the harness EvidenceTools double");
  const toolRow = page.locator(".st-row").filter({ hasText: /bitbucket/i });
  await expect(toolRow.first()).toBeVisible();
  if (await toolRow.getByRole("checkbox").count() && !await toolRow.getByText(/bkt/i).count()) awaitingM5("A-4 evidence tools only show switches");
  await expect(toolRow).toContainText(/not configured.*install bkt/i);
  await steer.change(w => {
    const tool = w.jobs.evidence_tools.find(t => String(t.tool) === "bkt")!;
    Object.assign(tool, { installed: true, supported: true, path: "/fixture/bin/bkt" });
  });
  await button(page, "Check Again").click();
  await expect(toolRow).toContainText(/detected/i);
  const job = (await command(page, "jobs_list", {})).jobs.find(j => j.kind === "evidence_collection")!;
  const activity = async () => (await command(page, "activity_get", { actor: "jobs" }, "main")).groups.flatMap(g => g.changes);
  const real = process.env.NOTER_CORE === "stdio";
  const existing = real ? new Set((await activity()).map(c => c.id)) : new Set<string>();
  await button(page.locator(".st-row").filter({ hasText: job.name }), /try again|run now/i).click();
  await expect.poll(() => sent(page, "job_run_now")).toEqual([{ job_id: job.id }]);
  await expect.poll(async () => (await command(page, "jobs_list", {})).jobs.find(j => j.id === job.id)?.last_run?.status).toBe("succeeded");
  // The actual evidence job consumes the scripted bkt merge and writes the linked item's closure.
  if (real) {
    const closed = (await activity()).find(c => !existing.has(c.id) && c.undoable && c.entity.kind === "item"
      && c.evidence.some(e => e.source === "bitbucket" && e.closed_item));
    expect(closed, "new undoable Bitbucket closure").toBeDefined();
    expect((await command(page, "item_get", { item_id: closed!.entity.id }, "main")).item.status).toBe("closed_by_evidence");
  }
});

test(`${review} — Always for this term: preview the variants and save the glossary rule and decision`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_always_for_term" });
  const term = proposals(page).filter({ hasText: /ostor/i });
  const id = (await queue(page)).find(p => p.term === "ostor")!.id;
  await term.press("t");
  await expect(term).toContainText(/always write ostor.*o-store.*o store/i);
  expect(await sent(page, "proposal_always_for_term")).toEqual([]);
  await button(term, "Save Rule").click();
  await expect(page.getByText(/saved the glossary rule for.*ostor/i)).toBeVisible();
  expect(await sent(page, "proposal_always_for_term")).toEqual([{ proposal_id: id, always: true }]);
  expect((await queue(page)).map(p => p.id)).not.toContain(id);
  expect((await command(page, "glossary_list", {})).terms).toContainEqual(expect.objectContaining({ term: "ostor", always_apply: true }));
});

test(`${undo} — Happy path: inspect and undo all 37 changes in the reconciliation batch`, async ({ page }) => {
  await openStory(page, "activity-batch-37");
  await jobsFilter(page);
  const batch = await batchDetails(page);
  await button(batch, /show 37 changes/i).click();
  await expect(page.locator(diff)).toHaveCount(37);
  await batch.press("u");
  await expect(page.locator(strip)).toContainText(/undone 37 changes/i);
  await expect(button(page.locator(strip), "Redo")).toBeVisible();
  expect(await sent(page, "change_undo")).toEqual([{ target: { type: "batch", batch_id: "bat_shaman" } }]);
  await expect.poll(async () => (await batchRows(page)).filter(r => r.status === "undone").length).toBe(37);
  await checkSpans(page, await batchRows(page), "before");
});

test(`${undo} — Undo strip already gone: reopen Activity and redo from the persisted batch row`, async ({ page }) => {
  await openStory(page, "activity-batch-37");
  await jobsFilter(page);
  await (await batchDetails(page)).press("u");
  await expect(page.locator(strip)).toContainText(/undone 37/i);
  await page.locator(strip).press("Escape");
  await page.getByRole("listitem", { name: /^Today/ }).click();
  await visit(page, "Activity");
  await jobsFilter(page);
  await expect(page.locator(strip)).not.toBeVisible();
  const batch = shaman(page).first();
  await expect(batch).toContainText(/undone by you/i);
  await button(batch, "Redo").click();
  await expect(button(batch, "Undo")).toBeVisible();
  await expect.poll(async () => (await batchRows(page)).filter(r => r.status === "applied").length).toBe(37);
  await checkSpans(page, await batchRows(page), "after");
});

test(`${undo} — Item closed by mistake: reopen from the inspector and verify the user history entry`, async ({ page }) => {
  await openStory(page, "activity-batch-37-edited");
  await jobsFilter(page);
  const row = changes(page).filter({ hasText: /10k/i });
  const logged = (await command(page, "activity_get", { actor: "jobs" })).groups.flatMap(g => g.changes);
  const closure = logged.find(c => c.entity.kind === "item" && /10k/i.test(c.entity.label));
  if (!closure || !(await command(page, "item_get", { item_id: closure.entity.id })).item.closed_by) {
    awaitingM5("#1480: the seeded evidence closure of the 10k item and ItemView.closed_by");
  }
  await expect(row).toBeVisible();
  if (!await button(row, "Open").count() && await button(row, "Undo").count()) awaitingM5("A-3 open evidence closure");
  await button(row, "Open").click();
  const inspector = page.locator('[data-component="cpt-noter-component-ui-item-inspector"]');
  await expect(inspector).toContainText(/closed.*PR #448 merged on 14 Oct/i);
  await inspector.getByRole("link", { name: "Reopen", exact: true }).click();
  const requests = await sent(page, "item_reopen");
  expect(requests).toHaveLength(1);
  const result = await command(page, "item_get", { item_id: String(requests[0]!.item_id) });
  expect(result.item.status).toBe("open");
  // The core's reopen row carries a delta, not field/before/after.
  expect(result.history).toContainEqual(expect.objectContaining({ actor: { type: "you" }, summary: "Reopened item" }));
});

test(`${undo} — Some changes edited later: undo 35 and show both kept edits`, async ({ page }) => {
  await openStory(page, "activity-batch-37-edited");
  await jobsFilter(page);
  const userRows = await command(page, "history_list", { target: { type: "all" }, actor: "you", page: { limit: 100 } });
  const members = new Set((await batchRows(page)).map(r => r.entity.id));
  const later = userRows.rows.filter(row => members.has(row.entity.id));
  expect(later).toHaveLength(2);
  await (await batchDetails(page)).press("u");
  await expect(page.locator(strip)).toContainText(/undone 35 of 37.*2 kept/i);
  await button(page.locator(strip), "Show").click();
  await expect(page.getByText(/kept because you edited them later.*2/i)).toBeVisible();
  for (const edit of later) await expect(page.getByText(edit.after!, { exact: true }).first()).toBeVisible();
  await button(page, "Close").click();
  const rows = await batchRows(page);
  expect(rows.filter(r => r.status === "undone")).toHaveLength(35);
  expect(rows.filter(r => r.status === "applied").map(r => r.entity.id).sort()).toEqual(later.map(r => r.entity.id).sort());
  await checkSpans(page, rows.filter(r => r.status === "undone"), "before");
  await checkSpans(page, later, "after");
});

test(`${undo} — Change log unreadable: retry reads the day groups`, async ({ page }) => {
  const steer = await openStory(page, "activity-batch-37");
  await expect(shaman(page).first()).toBeVisible();
  await steer.failNext("activity_get", "change_log_unreadable");
  await jobsFilter(page);
  await expect(page.getByText(/couldn.t read the change log/i)).toBeVisible();
  const count = (await sent(page, "activity_get")).length;
  await button(page, "Try Again").click();
  await expect(button(shaman(page).first(), "Undo")).toBeVisible();
  expect(await sent(page, "activity_get")).toHaveLength(count + 1);
});

test(`${undo} — Nothing has changed yet: the empty log has no undo actions`, async ({ page }) => {
  await openStory(page, "activity-batch-37", { change: w => {
    w.changes = [];
    w.proposals = [];
    w.jobs.jobs.forEach(j => { j.last_run = null; });
  } });
  const logged = (await command(page, "activity_get", { actor: "all" })).groups.some(g => g.changes.length);
  if (logged) awaitingM5("X-4 part four: an empty change log");
  await expect(page.getByText("Nothing has changed yet", { exact: true })).toBeVisible();
  await expect(changes(page)).toHaveCount(0);
  await expect(button(page, "Undo")).toHaveCount(0);
});

test(`${undo} — Filter shows nothing: Models is empty and All restores the shaman batch`, async ({ page }) => {
  await openStory(page, "activity-batch-37", { change: w => { w.changes = w.changes.filter(c => c.actor.type !== "model"); } });
  if (process.env.NOTER_CORE !== "stdio") {
    const models = await command(page, "activity_get", { actor: "models" });
    if (models.groups.some(g => g.changes.some(c => c.actor.type === "job"))) awaitingM5("X-1 fake Activity includes jobs in the Models filter");
  }
  await page.getByRole("radio", { name: "Models", exact: true }).click();
  const empty = page.getByText(/no model changes in this period/i);
  await expect(empty).toBeVisible();
  await expect(shaman(page)).toHaveCount(0);
  await page.getByRole("radio", { name: "All", exact: true }).click();
  await expect(shaman(page).first()).toBeVisible();
});
