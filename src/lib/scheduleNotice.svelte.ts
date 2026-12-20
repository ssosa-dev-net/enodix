// What a change to a saved job did to its schedules (#329): renaming a job
// takes its schedules along, deleting it removes them. The Schedules panel
// shows the note and lists the schedules again.

export const scheduleNotice = $state<{ text: string | null; revision: number }>(
  { text: null, revision: 0 },
);

/** The schedules may have changed; `text` says how, if it says anything. */
export function schedulesChanged(text: string | null) {
  scheduleNotice.revision += 1;
  if (text) scheduleNotice.text = text;
}
