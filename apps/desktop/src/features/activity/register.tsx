// Registers Activity with the shell: the sixth section (⌘6).
import { useState } from "react";
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { ActivityPage } from "./ActivityPage";
import { proposalOf, remembered, type ActivityFilter } from "./activity";

function Page({ focusId }: { focusId: string | null }) {
  const [filter, setFilter] = useState<ActivityFilter>(focusId ? "proposals" : remembered.filter);
  return <ActivityPage focusId={focusId} filter={filter} setFilter={(f) => (setFilter((remembered.filter = f)))} />;
}

registerPage("activity", { title: () => t("activity.title"), subtitle: () => t("activity.subtitle"), render: (route) => <Page key={route.key} focusId={proposalOf(route.key)} /> });
