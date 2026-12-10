// Registers Activity with the shell: the sixth section (⌘6).
import { useState } from "react";
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { ActivityPage } from "./ActivityPage";
import { remembered, type ActivityFilter } from "./activity";

function Page() {
  const [filter, setFilter] = useState<ActivityFilter>(remembered.filter);
  return <ActivityPage filter={filter} setFilter={(f) => (setFilter((remembered.filter = f)))} />;
}

registerPage("activity", { title: () => t("activity.title"), render: () => <Page /> });
