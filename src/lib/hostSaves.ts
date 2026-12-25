// Host and folder saves run one after another, each on the item as the last
// one left it, so that a quick second edit never sends a copy that undoes
// the first. The next is sent once the one before is answered, which on a
// file server can take a while (#494), and the window goes on meanwhile. The
// shell keeps the order of what it was sent, but knows nothing of a save
// still waiting here: whoever acts on hosts (connects, plans a job) waits
// for these first.

let last: Promise<unknown> = Promise.resolve();

/** Runs `save` once the ones queued before it are done, however they ended;
 * answers as it does. */
export function queueSave<T>(save: () => Promise<T>): Promise<T> {
  const run = last.then(save);
  last = run.catch(() => {});
  return run;
}

/** Resolves once every save queued so far is done, however it ended; with
 * `atMost`, after that many milliseconds at the latest. */
export async function hostSavesDone(atMost?: number): Promise<void> {
  if (atMost === undefined) {
    await last;
    return;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise((resolve) => {
    timer = setTimeout(resolve, atMost);
  });
  await Promise.race([last, late]);
  clearTimeout(timer);
}
