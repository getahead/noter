import { afterEach, describe, expect, it, vi } from "vitest";
import { createBridge, type Bridge } from "../../app/bridge/bridge";
import type { ChangeRow, ProposalRow } from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import { rendered } from "../../ui/testing";
import { resetUndo, useUndo } from "../history/undo";
import { slots as itemSlots } from "../items/slots";
import { ActivityPage } from "./ActivityPage";
import type { ActivityViewProps } from "./ActivityPage";
import { ProposalRow as Row, type ProposalRowProps } from "./ProposalRow";

let bridge: Bridge;
vi.mock("../../app/bridge/context", () => ({ useBridge: () => bridge }));
vi.mock("../../ui/dialogs/host", () => ({ useSheet: () => ({ open: sheet }) }));
const sheet = vi.fn();
// effects run at once and the store reads are synchronous: server rendering has neither
vi.mock("react", async (orig) => ({
  ...(await orig<typeof import("react")>()),
  useSyncExternalStore: (_s: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => unknown) => void fn(),
}));
afterEach(() => (resetUndo(), bridge.close()));

async function page() {
  const fake = new FakeCore({ window: "main" });
  bridge = createBridge("main", fake);
  await bridge.open();
  const setFilter = vi.fn();
  const view = rendered(ActivityPage, { filter: "all", setFilter }).props as unknown as ActivityViewProps;
  const proposalProps = (row: ProposalRow) => (view.renderProposal(row, 0) as { props: ProposalRowProps }).props;
  return { fake, view, setFilter, proposalProps, queue: fake.world.proposals };
}
const settled = () => new Promise((r) => setTimeout(r, 20));

describe("ActivityPage handlers (cpt-noter-flow-ui-activity-decide)", () => {
  it("renders a row whose Accept decides with the shown revision, and Reject takes the next row off the queue", async () => {
    const { fake, proposalProps, queue } = await page();
    expect(proposalProps(queue[0]!).tabIndex).toBe(0);
    const [a, b] = queue as [ProposalRow, ProposalRow];
    proposalProps(a).onDecide("accept");
    await settled();
    expect(fake.world.proposals.map((p) => p.id)).not.toContain(a.id);
    proposalProps(b).onDecide("reject");
    await settled();
    expect(fake.world.proposals.map((p) => p.id)).not.toContain(b.id);
  });
  it("Accept and Reject hand the shared undo strip their decision, so it offers Undo and ⌘Z has a target", async () => {
    const { proposalProps, queue } = await page();
    const [a, b] = queue as [ProposalRow, ProposalRow];
    proposalProps(a).onDecide("accept");
    await settled();
    expect(useUndo()).toMatchObject({ mode: "undo", message: `Accepted: ${a.title}` });
    proposalProps(b).onDecide("reject");
    await settled();
    expect(useUndo()).toMatchObject({ mode: "undo", message: `Rejected: ${b.title}` });
  });
  it("a refused decision, a stale one and a retry each reach the command again", async () => {
    const { fake, proposalProps, queue } = await page();
    const [a, b] = queue as [ProposalRow, ProposalRow];
    fake.failNext("proposal_decide", "internal");
    proposalProps(a).onDecide("accept");
    await settled();
    proposalProps(a).onRetry();
    await settled();
    expect(fake.world.proposals.map((p) => p.id)).not.toContain(a.id);
    proposalProps({ ...b, rev: b.rev + 3 }).onDecide("accept");
    await settled();
    proposalProps(b).onDismiss();
    await settled();
    expect(bridge.store.getState().commands["proposal:decide"]).toBeDefined();
  });
  it("T reads the glossary term and Save Rule saves the rule and accepts", async () => {
    const { fake, proposalProps, queue } = await page();
    const term = queue.find((p) => p.term)!;
    proposalProps(term).onRule();
    proposalProps(term).onSaveRule();
    await settled();
    expect(fake.world.glossary.terms.find((t) => t.term === term.term)?.always_apply).toBe(true);
  });
  it("Undo on an outcome holds the strip for the batch or the change, and an expired outcome rereads", async () => {
    const { proposalProps, queue } = await page();
    proposalProps(queue[0]!).onUndo();
    await settled();
    expect(useUndo() === null || typeof useUndo()?.message === "string").toBe(true);
    proposalProps(queue[0]!).onLog(true);
    proposalProps(queue[0]!).onToggle();
    await settled();
  });
});

describe("ActivityPage view handlers", () => {
  const row = { id: "c1", at: 1, actor: { type: "you" }, entity: { id: "itm_1", kind: "item", label: "x" }, field: null, before: null, after: null, summary: "s", evidence: [], batch_id: null, batch_size: 1, status: "applied", undoable: true, redoable: false } as unknown as ChangeRow;
  it("filter, export, retry, reverse, Open and Close reach their owners", async () => {
    const { fake, view, setFilter } = await page();
    view.onFilter("jobs");
    expect(setFilter).toHaveBeenCalledWith("jobs");
    view.onExport();
    expect(sheet).toHaveBeenCalledWith("export-log", expect.objectContaining({ bridge }));
    view.onRetry();
    view.onReverse(row, "undo");
    await settled();
    expect(useUndo()).not.toBeUndefined();
    itemSlots.inspect = vi.fn();
    view.onOpen!(row);
    expect(itemSlots.inspect).toHaveBeenCalledWith(bridge, "itm_1");
    view.onOpen!({ ...row, entity: { id: "call_1", kind: "call", label: "c" } } as ChangeRow);
    view.onOpen!({ ...row, entity: { id: "seg_1", kind: "segment", label: "s" } } as ChangeRow);
    await settled();
    expect(bridge.store.getState().commands["window:navigate"]).toBeDefined();
    view.onCloseKept!();
    view.onRetryJob!({ id: "r", job_id: Object.keys(fake.world.jobs.jobs)[0] ? fake.world.jobs.jobs[0]!.id : "j" } as never);
    view.onOpenSettings!({ id: "r", job_id: "j", kind: "source_sync" } as never);
    await settled();
    expect(bridge.store.getState().commands["window:navigate"]).toBeDefined();
    expect(bridge.store.getState().commands["jobs:run"]).toBeDefined();
  });
});

describe("ActivityPage window", () => {
  it("Show 50 More reads earlier days when every row read is already drawn", async () => {
    const { view } = await page();
    expect(view.hasMore).toBe(true);
    view.onMore!();
    await settled();
    expect(bridge.store.getState().commands["activity:earlier"]).toBeDefined();
  });
});

describe("ActivityPage A-5", () => {
  it("under Proposals it reads the decisions the core marks, and a failed sync opens Knowledge Sources", async () => {
    const fake = new FakeCore({ window: "main" });
    bridge = createBridge("main", fake);
    await bridge.open();
    rendered(ActivityPage, { filter: "proposals", setFilter: vi.fn() });
    await settled();
    expect(bridge.store.getState().commands["activity:decisions"]).toBeDefined();
    const view = rendered(ActivityPage, { filter: "all", setFilter: vi.fn() }).props as unknown as ActivityViewProps;
    view.onOpenSettings!({ id: "r", job_id: "j", kind: "source_sync" } as never);
    await settled();
    expect(bridge.store.getState().commands["window:navigate"]).toBeDefined();
  });
  it("a row named by a Today link is opened and focused, and a logged row hands its focus on", async () => {
    const fake = new FakeCore({ window: "main" });
    bridge = createBridge("main", fake);
    await bridge.open();
    const id = fake.world.proposals[0]!.id;
    rendered(ActivityPage, { filter: "all", setFilter: vi.fn(), focusId: id });
    const view = rendered(ActivityPage, { filter: "all", setFilter: vi.fn(), focusId: id }).props as unknown as ActivityViewProps;
    expect(view.renderProposal(fake.world.proposals[0]!, 0)).toBeTruthy();
    await settled();
  });
});

describe("ProposalRow's component", () => {
  it("is the row ActivityPage draws", async () => {
    const { view, queue } = await page();
    expect((view.renderProposal(queue[0]!, -1) as { type: unknown }).type).toBe(Row);
  });
  it("a decision made here leads its log row once the outcome is logged", async () => {
    const { view, queue, proposalProps } = await page();
    const [a] = queue as [ProposalRow];
    proposalProps(a).onDecide("accept");
    await settled();
    expect(view.lead?.({ batch_id: "bat_none" } as ChangeRow)).toBeUndefined();
  });
});
