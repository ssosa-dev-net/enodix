// The multi-send group as this window last read it (#117): the status line
// keeps it up to date (`GroupStatus.svelte`), and a member's terminal reads
// from it whether the group holds a production device, for its frame.

import type { GroupOverview } from "./layout";

export const groupView = $state<{ overview: GroupOverview | null }>({
  overview: null,
});
