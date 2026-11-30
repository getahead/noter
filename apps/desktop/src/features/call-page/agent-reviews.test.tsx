// The Agent Reviews view (PC-R7): a call's own reviews, the thumbs, the offer of the view by the copilot flag.
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { createBridge, type Bridge } from "../../app/bridge/bridge";
import type { OutputSection, RoleReview } from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import { find, rendered } from "../../ui/testing";
import { AgentReviewsView, ReviewRow } from "./AgentReviewsView";
import { holdOutputs, resetOutputsCache } from "./outputs-cache";
import { useViews } from "./views";
import "./register";

let bridge: Bridge;
afterEach(() => (bridge.close(), resetOutputsCache()));

const review = (id: string, name: string, rating: RoleReview["rating"] = null): RoleReview => ({
  agent: { id: `ag_${id}`, name, badge: "person" } as RoleReview["agent"], summary_id: id, rev: 1, body_md: `Review by **${name}**`, rating, user_edited: false,
  writer: { runtime: "claude_api_key", model: "Sonnet", skill: "architect.md", skill_version: "v2", generated_at: Date.UTC(2026, 9, 2, 10, 51), from_pass: "live" },
});
const section = (reviews: RoleReview[]): OutputSection =>
  ({ kind: "role_reviews", state: { type: "ready" }, summary_id: null, rev: null, body_md: null, items: [], reviews, writer: null, user_edited: false, regenerated_with_edits: false, names_updated: false, version_count: 0 }) as OutputSection;

async function open(reviews: RoleReview[]) {
  const fake = new FakeCore({ window: "main" });
  bridge = createBridge("main", fake);
  await bridge.open();
  const call = fake.world.calls.find((c) => c.status === "ready")!;
  fake.world.outputs = [{ call_id: call.id, status: "ready", sections: [section(reviews)], archive: "none", review_waiting: 0, sensitive: false, written_locally: false } as never];
  holdOutputs(fake.world.outputs[0]);
  const sent: Array<[string, unknown]> = [];
  const invoke = fake.invoke.bind(fake);
  fake.invoke = ((cmd: string, args: unknown) => (sent.push([cmd, args]), (invoke as (...a: unknown[]) => unknown)(cmd, args))) as typeof fake.invoke;
  return { fake, id: call.id, sent };
}

describe("AgentReviewsView", () => {
  it("draws every review the call holds, whatever is enabled today, with agent, meta line and thumbs", async () => {
    const { id } = await open([review("sum_a", "Architect"), review("sum_gone", "Retired agent")]);
    const html = renderToString(<AgentReviewsView bridge={bridge} callId={id} />);
    expect(html).toContain("Architect");
    expect(html).toContain("Retired agent");
    expect(html).toContain("Claude Code · Sonnet · skill architect.md v2");
    expect(html).toContain("Useful");
    expect(html).toContain("Not Useful");
    expect(html).not.toContain("Cards from this call"); // none arrived: no empty heading
  });

  it("says so when the call has no review and no card", async () => {
    const { id } = await open([]);
    expect(renderToString(<AgentReviewsView bridge={bridge} callId={id} />)).toContain("No agent reviews or cards for this call");
  });

  it("a thumb sends role_review_rate for that review, and the pressed one clears it", async () => {
    const { sent } = await open([review("sum_a", "Architect"), review("sum_b", "QA", "up")]);
    const prefs = bridge.store.getState().app!.prefs;
    const press = (r: RoleReview, label: string) => (find(rendered(ReviewRow, { bridge, review: r, prefs }), (p) => p.label === label).props.onAction as () => void)();
    press(review("sum_a", "Architect"), "Useful");
    press(review("sum_b", "QA", "up"), "Useful");
    await new Promise((r) => setTimeout(r, 50));
    expect(sent.filter(([c]) => c === "role_review_rate").map(([, a]) => a)).toEqual([{ summary_id: "sum_a", rating: "up" }, { summary_id: "sum_b", rating: null }]);
  });
});

describe("the views a call page offers", () => {
  const offered = async (flagOn: boolean) => {
    const fake = new FakeCore({ window: "main" });
    fake.world.copilot.flag_on = flagOn;
    if (fake.world.app.copilot) fake.world.app.copilot.flag_on = flagOn;
    bridge = createBridge("main", fake);
    await bridge.open();
    return renderToString(<>{rendered(() => <>{useViews(bridge).join(",")}</>, {})}</>);
  };
  it("lists Agent Reviews only while the copilot flag is on", async () => {
    expect(await offered(true)).toContain("agent_reviews");
    bridge.close();
    expect(await offered(false)).not.toContain("agent_reviews");
  });
});
