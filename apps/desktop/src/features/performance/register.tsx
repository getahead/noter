// Registers Performance with the shell: the eighth section (⌘8) with its own toolbar (PF-R1).
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { PerformancePage } from "./PerformancePage";
import { PerformanceToolbar } from "./PerformanceToolbar";

registerPage("performance", { title: () => t("perf.title"), render: () => <PerformancePage />, toolbar: PerformanceToolbar, search: false });
