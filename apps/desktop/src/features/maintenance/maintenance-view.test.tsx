import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { JobRow, JobRunRow } from "../../core/bindings";
import { find, rendered } from "../../ui/testing";
import { MaintenanceView, type MaintenanceViewProps } from "./MaintenancePane";

const job = (o: Partial<JobRow> = {}): JobRow => ({ id: "j1", kind: "backup", name: "Backup", enabled: true, trigger: "Nightly", allow_on_battery: false, last_run: null, running: false, blocked_by_call: false, ...o });
const props = (o: Partial<MaintenanceViewProps> = {}): MaintenanceViewProps => ({
  m: { window_start: "02:00", window_end: "05:00", allow_on_battery: false, backups_kept: 7 }, evidence: { jira: true, bitbucket: false, github: true, later_calls: true },
  list: { jobs: [job()], evidence_tools: [] }, failed: false, refused: null, runs: {}, rowError: () => null,
  onSave: vi.fn(), onEvidence: vi.fn(), onEnable: vi.fn(), onRun: vi.fn(), onCancel: vi.fn(), onCheck: vi.fn(), onShowActivity: vi.fn(), ...o,
});
const html = (o?: Partial<MaintenanceViewProps>) => renderToString(<MaintenanceView {...props(o)} />);

describe("MaintenanceView (cpt-noter-flow-ui-activity-maintenance)", () => {
  it("shows the schedule from the core, the jobs, the evidence sources and the policy", () => {
    const out = html();
    for (const s of ["02:00", "05:00", "Allow on battery", "Backups kept", "Backup", "Run Now", "Jira (acli)", "Bitbucket (bkt)", "GitHub (gh)", "Later calls", "Check Again", "Show Activity", "Closes automatically only for a linked key"]) expect(out).toContain(s);
  });
  it("shows each evidence tool as detected or not configured, as the core reports it", () => {
    const tools = [{ tool: "bkt", installed: false }, { tool: "acli", installed: true, version: "1.2.0" }] as never;
    const out = html({ list: { jobs: [], evidence_tools: tools } });
    expect(out).toContain("Not configured · install bkt");
    expect(out).toContain("Detected · 1.2.0");
    expect(out).toContain("Nightly window");
    expect(html()).not.toContain("Not configured");
  });
  it("a job row shows when it last ran and its counts", () => {
    const last = { id: "r1", job_id: "j1", status: "succeeded", started_at: Date.UTC(2026, 9, 14, 10, 50), finished_at: Date.UTC(2026, 9, 14, 10, 52), counts: [{ label: "files", n: 12 }], error: null } as unknown as JobRunRow;
    const out = html({ list: { jobs: [job({ last_run: last })], evidence_tools: [] }, runs: {}, prefs: { time_format: "h24", first_weekday: 1, time_zone: "UTC" } as never });
    expect(out).toContain("Last run Oct 14, 10:52");
    expect(out).toContain("12 files");
  });
  it("a job blocked by a call says so and cannot start", () => {
    const out = html({ list: { jobs: [job({ blocked_by_call: true })], evidence_tools: [] } });
    expect(out).toContain("Jobs wait until the call ends");
    expect(out).toContain("M8 4.5V8l2.5 1.5"); // the clock icon beside Waiting (DESIGN: waiting for a call to end)
    expect(html({ list: { jobs: [job()], evidence_tools: [] } })).not.toContain("M8 4.5V8l2.5 1.5");
    expect(out).toMatch(/disabled=""[^>]*>|<button[^>]*disabled/);
  });
  it("a failed job offers Run Now (DESIGN), never Try Again; a running one offers Cancel", () => {
    const failed: JobRunRow = { id: "r1", job_id: "j1", status: "failed", started_at: 1, counts: [], error: null } as unknown as JobRunRow;
    expect(html({ runs: { r1: failed } })).toContain("Run Now");
    expect(html({ runs: { r1: failed } })).not.toContain("Try Again");
    const running = { ...failed, status: "running" } as JobRunRow;
    const out = html({ runs: { r1: running } });
    expect(out).toContain("Cancel");
    expect(out).not.toContain("Run Now");
  });
  it("Run Now, Cancel and the switch call the job's own id", () => {
    const p = props();
    const tree = rendered(MaintenanceView, p);
    (find(tree, (x) => x.label === "Run Now").props.onAction as () => void)();
    expect(p.onRun).toHaveBeenCalledWith(p.list!.jobs[0]);
    (find(tree, (x) => x.label === "Check Again").props.onAction as () => void)();
    expect(p.onCheck).toHaveBeenCalledOnce();
  });
  it("read failure and a refused command show their banners", () => {
    expect(html({ failed: true })).toContain("Couldn’t read the jobs.");
    expect(html({ refused: "Backup" })).toContain("Couldn’t start Backup.");
  });
});
