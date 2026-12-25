// Host and folder saves run one after another, each on the item as the last
// one left it, so that a quick second edit never sends a copy that undoes
// the first. Renames, moves and deletes are queued with them, so that no
// save names a host by the path it had. The next is sent once the one before
// is answered, which on a file server can take a while (#494), and the
// window goes on meanwhile. The shell keeps the order of what it was sent,
// but knows nothing of what still waits here: whoever acts on hosts
// (connects, plans a job) waits for these first. Never from inside one of
// them: it would wait for itself.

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
export function hostSavesDone(atMost?: number): Promise<void> {
  return doneWithin(last, atMost);
}

/** Resolves once `saves` is; with `atMost`, after that many milliseconds at
 * the latest. */
export async function doneWithin(
  saves: Promise<unknown>,
  atMost?: number,
): Promise<void> {
  if (atMost === undefined) {
    await saves;
    return;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise((resolve) => {
    timer = setTimeout(resolve, atMost);
  });
  await Promise.race([saves, late]);
  clearTimeout(timer);
}
