// The Add Mapping prefill a deep link carries: the brief sheet's **Add Mapping…** opens Settings › Repositories with
// the project key the dialog starts with. Each request opens the dialog once, however often the pane mounts.
import type { NavTarget } from "../../core/bindings";

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-mapping
export function mappingPrefill(nav: NavTarget | null, seen: WeakSet<object>): string | null {
  if (!nav || nav.type !== "settings" || nav.pane !== "repositories" || seen.has(nav)) return null;
  const key = nav.unmapped_key?.trim();
  if (!key) return null;
  seen.add(nav);
  return key;
}
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-mapping
