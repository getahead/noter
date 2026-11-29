import { describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { getSkill, resetSkill, saveSkill, SKILL_LOADING } from "./skill";

const ok = (data: unknown) => ({ status: "ok", data });
const fail = (code: string) => ({ status: "error", error: { code, message: "", retryable: false, detail: null } });
const skill = (o = {}) => ({ agent_id: "a", rev: 1, body_md: "# A", is_default: true, missing: false, ...o });

function make(over: Record<string, unknown> = {}) {
  const core = {
    agentSkillGet: vi.fn(async () => ok(skill())),
    agentSkillSave: vi.fn(async ({ body_md }: { body_md: string }) => ok(skill({ rev: 2, body_md, is_default: false }))),
    agentSkillReset: vi.fn(async () => ok(skill({ rev: 3 }))),
    ...over,
  };
  return { core, bridge: { core, act: (_k: string, _c: string, f: () => unknown) => f() } as unknown as Bridge };
}

describe("skill editor (cpt-noter-flow-ui-agents-skill)", () => {
  it("reads the skill, or reports it missing without sample text, or a read error", async () => {
    expect(await getSkill(make().bridge, "a")).toMatchObject({ status: "READY", skill: { body_md: "# A" } });
    expect(await getSkill(make({ agentSkillGet: async () => ok(skill({ missing: true, body_md: "" })) }).bridge, "a")).toMatchObject({ status: "MISSING" });
    expect(await getSkill(make({ agentSkillGet: async () => fail("internal") }).bridge, "a")).toMatchObject({ status: "ERROR", error: "Couldn’t read the agents." });
  });
  it("saves the draft with the skill's revision; an empty body is refused in place", async () => {
    const m = make();
    const s = await getSkill(m.bridge, "a");
    expect(await saveSkill(m.bridge, { ...s, draft: "  " })).toMatchObject({ draft: "  ", error: "The skill can’t be empty." });
    const saved = await saveSkill(m.bridge, { ...s, draft: "# B" });
    expect(m.core.agentSkillSave).toHaveBeenCalledWith({ agent_id: "a", rev: 1, body_md: "# B" });
    expect(saved).toMatchObject({ draft: null, error: null, skill: { rev: 2, body_md: "# B" } });
    expect(await saveSkill(m.bridge, { ...SKILL_LOADING, draft: "x" })).toMatchObject({ error: "The skill can’t be empty." });
  });
  it("a conflict keeps the typed text and takes the newer revision for the next save", async () => {
    const m = make({ agentSkillSave: async () => fail("conflict") });
    const s = await getSkill(m.bridge, "a");
    m.core.agentSkillGet.mockResolvedValueOnce(ok(skill({ rev: 7, body_md: "# newer" })) as never);
    expect(await saveSkill(m.bridge, { ...s, draft: "# mine" })).toMatchObject({ draft: "# mine", skill: { rev: 7 }, error: expect.stringMatching(/changed elsewhere/) });
  });
  it("other save refusals keep the draft", async () => {
    const m = make({ agentSkillSave: async () => fail("internal") });
    const s = await getSkill(m.bridge, "a");
    expect(await saveSkill(m.bridge, { ...s, draft: "# x" })).toMatchObject({ draft: "# x", error: "Couldn’t save that change." });
    m.core.agentSkillSave = vi.fn(async () => fail("invalid_input")) as never;
    expect((await saveSkill(m.bridge, { ...s, draft: "# x" })).error).toBe("The skill can’t be empty.");
  });
  it("reset restores the built-in at once; a missing file comes back quietly; a refusal keeps the state", async () => {
    const m = make();
    const ready = await getSkill(m.bridge, "a");
    expect(await resetSkill(m.bridge, { ...ready, draft: "x" }, "a")).toMatchObject({ status: "READY", draft: null, reset: true, skill: { rev: 3 } });
    expect(await resetSkill(m.bridge, { ...ready, status: "MISSING" }, "a")).toMatchObject({ status: "READY", reset: false });
    const failing = make({ agentSkillReset: async () => fail("internal") });
    expect(await resetSkill(failing.bridge, ready, "a")).toMatchObject({ status: "READY", error: "Couldn’t save that change." });
  });
});
