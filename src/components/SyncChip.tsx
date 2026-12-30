import clsx from "clsx";

import { syncChip, syncSentence } from "../lib/sync";
import type { InstanceSync } from "../lib/types";

/** How an instance that is on two computers stands. Nothing while all is well. */
export default function SyncChip({ sync }: { sync: InstanceSync | undefined }) {
  const chip = syncChip(sync);
  if (!chip) return null;
  return (
    <span
      className={clsx("badge", chip.warn && "badge-warn")}
      title={syncSentence(sync) ?? undefined}
    >
      {chip.label}
    </span>
  );
}
