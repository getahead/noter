import { describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { getSkill, importSkill, lineDiff, pickVersion, resetSkill, saveSkill, SKILL_LOADING, toggleCompare } from "./skill";

const ok = (data: unknown) => ({ status: "ok", data });
const fail = (code: string) => ({ status: "error", error: { code, message: "", retryable: false, detail: null } });
const skill = (o = {}) => ({ agent_id: "a", rev: 1, body_md: "# A", is_default: true, missing: false, ...o });

function make(over: Record<string, unknown> = {}) {
  const core = {
    agentSkillGet: vi.fn(async () => ok(skill())),
    agentSkillSave: vi.fn(async ({ body_md }: { body_md: string }) => ok(skill({ rev: 2, body_md, is_default: false }))),
    agentSkillVersions: vi.fn(async () => ok({ agent_id: "a", versions: [{ rev: 3, kind: "user_edit", created_at: 3, current: true }, { rev: 2, kind: "built_in", created_at: 2, current: false }] })),
    agentSkillVersionGet: vi.fn(async ({ rev }: { rev: number }) => ok({ version: {}, body_md: rev === 2 ? "# built-in" : "# other" })),
    agentSkillImport: vi.fn(async () => ok(skill({ rev: 9, body_md: "# file", change_id: "chg_i" }))),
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
  it("choosing a version reads it through the core and drafts its text; the same text is no draft", async () => {
    const m = make();
    const s = await getSkill(m.bridge, "a");
    expect(s.versions).toHaveLength(2);
    expect(await pickVersion(m.bridge, s, 2)).toMatchObject({ draft: "# built-in" });
    expect(m.core.agentSkillVersionGet).toHaveBeenCalledWith({ agent_id: "a", rev: 2 });
    expect((await pickVersion(m.bridge, { ...s, skill: { ...s.skill!, body_md: "# other" } }, 5)).draft).toBeNull();
    m.core.agentSkillVersionGet.mockResolvedValueOnce(fail("not_found") as never);
    expect((await pickVersion(m.bridge, s, 2)).error).toBe("Couldn’t read the agents.");
    expect(await pickVersion(m.bridge, SKILL_LOADING, 2)).toBe(SKILL_LOADING);
  });
  it("compare reads the newest built-in version, and toggles off", async () => {
    const m = make();
    const s = await getSkill(m.bridge, "a");
    const on = await toggleCompare(m.bridge, s);
    expect(on.compare).toBe("# built-in");
    expect((await toggleCompare(m.bridge, on)).compare).toBeNull();
    expect((await toggleCompare(m.bridge, { ...s, versions: [] })).error).toBe("Couldn’t read the agents.");
  });
  it("Choose File… goes through the core; closing the panel changes nothing; reset and import carry their Undo", async () => {
    const m = make({ agentSkillReset: async () => ok(skill({ rev: 4, change_id: "chg_r" })) });
    const s = await getSkill(m.bridge, "a");
    expect(await importSkill(m.bridge, s, "Architect")).toMatchObject({ skill: { rev: 9 }, undo: { change_id: "chg_i", message: "Architect skill imported" } });
    expect(m.core.agentSkillImport).toHaveBeenCalledWith({ agent_id: "a" });
    expect((await resetSkill(m.bridge, s, "a", "Architect")).undo).toMatchObject({ change_id: "chg_r" });
    m.core.agentSkillImport.mockResolvedValueOnce(fail("cancelled") as never);
    expect(await importSkill(m.bridge, s, "Architect")).toBe(s);
    m.core.agentSkillImport.mockResolvedValueOnce(fail("internal") as never);
    expect((await importSkill(m.bridge, s, "Architect")).error).toBe("Couldn’t save that change.");
    expect(await importSkill(m.bridge, SKILL_LOADING, "x")).toBe(SKILL_LOADING);
  });
  it("lineDiff marks added and removed lines against the built-in", () => {
    expect(lineDiff("a\nb", "a\nc")).toEqual([{ kind: "same", text: "a" }, { kind: "add", text: "c" }, { kind: "del", text: "b" }]);
  });
});
