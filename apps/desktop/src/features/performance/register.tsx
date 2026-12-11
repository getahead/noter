// Registers Performance with the shell: the eighth section (⌘8) with its own toolbar (PF-R1).
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { CallPerformanceToolbar } from "./CallPerformanceToolbar";
import { CallPerformancePage } from "./CallPerformancePage";
import { callIdOf } from "./call-model";
import { PerformanceBanners } from "./PerformanceBanners";
import { PerformancePage } from "./PerformancePage";
import { PerformanceToolbar } from "./PerformanceToolbar";

registerPage("performance", { title: () => t("perf.title"), render: () => <PerformancePage />, toolbar: PerformanceToolbar, banners: PerformanceBanners, search: false });
// A pushed call: the same toolbar, the call's tick table (the core's `performance` nav target carries a call id).
registerPage("performance", { title: () => t("perf.call.title"), render: (route) => <CallPerformancePage callId={callIdOf(route.key)!} />, toolbar: CallPerformanceToolbar, search: false }, (route) => callIdOf(route.key) !== null);
