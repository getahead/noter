// A close_item proposal shows the evidence that justifies it (quote, source, span link, confidence) in its details
// before Accept or Reject (docs/features/core/core-evidence-proposals.md `inst-decide-inspect`; Activity row, #1636).
// The real core's proposal comes from the local-model double (harness.speech_*); the fake core's from a seeded span.
import { PAST_CALL } from "../support/world-presets";
import { sent } from "./support/call-page";
import { command, openStory } from "./support/activity-story";
import { expect, test } from "./support/fixtures";
import { HOME, SAID, SAID_TEXT, speechCandidate } from "./support/speech-world";

const review = "cpt-noter-seq-activity-review-proposals";
const real = process.env.NOTER_CORE === "stdio";

test(`${review} — Evidence: a close proposal shows its quote, source, span link and confidence before Accept`, async ({ page }) => {
  const steer = await openStory(page, "activity-proposals", {
    change: (w) => {
      if (real) return speechCandidate(w);
      const close = w.proposals.find((p) => p.kind === "close_item")!;
      close.evidence = [{ ...close.evidence[0]!, source: "call", summary: SAID_TEXT, confidence: "low", span: { call_id: PAST_CALL, t0_ms: 12000, t1_ms: 20000 } }];
      close.title = "Close “Move the notifications refactor behind the new queue”";
    },
  });
  if (real) {
    await steer.invoke("harness.speech_spans", { segment_ids: [SAID], reason: "Dmitri says the refactor shipped." });
    const job = (await command(page, "jobs_list", {})).jobs.find((j) => j.kind === "evidence_collection")!;
    const { job_run_id } = await command(page, "job_run_now", { job_id: job.id });
    await expect.poll(async () => {
      const run = (await command(page, "jobs_list", {})).jobs.find((j) => j.id === job.id)?.last_run;
      return run?.id === job_run_id && ["succeeded", "failed", "cancelled"].includes(run.status);
    }).toBe(true);
    expect((await command(page, "item_get", { item_id: HOME })).item.status).toBe("open");
  }
  const row = page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').filter({ hasText: /notifications refactor/i });
  await expect(row).toBeVisible();
  await row.press("Enter");
  await expect(row).toContainText(SAID_TEXT);
  await expect(row).toContainText(/call/i);
  await expect(row).toContainText(/low confidence/i);
  await expect(row.locator("button.np-prov")).toBeVisible();
  expect(await sent(page, "proposal_decide")).toHaveLength(0); // all of it before a decision
});
