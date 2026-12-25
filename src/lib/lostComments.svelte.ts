// The comments an edit would remove from the files of the workspace (#533).
// The core refuses such an edit and says which comments; the window asks
// whether they may go (ConfirmLostComments.svelte), and only then is the
// edit made (`editing` in workspace.ts).

/** The comments that would go from one file (`LostComments` in the core). */
export interface LostComments {
  /** The file, from the workspace's root. */
  file: string;
  /** Each from its `#` on. */
  comments: string[];
}

/** The question open now, if any. */
export const lostComments = $state<{
  current: { lost: LostComments[]; answer: (go: boolean) => void } | null;
}>({ current: null });

/** The questions asked so far: each waits for the answer to the last. */
let asked: Promise<unknown> = Promise.resolve();

/** How many questions there were so far. */
let count = 0;
export const commentQuestions = () => count;

/** How often a workspace was left: its questions are not asked any more. */
let left = 0;

/** Asks whether the comments `lost` may go. */
export function mayGo(lost: LostComments[]): Promise<boolean> {
  const leftThen = left;
  count += 1;
  const answered = asked.then(() => {
    if (left !== leftThen) return false;
    return new Promise<boolean>((resolve) => {
      lostComments.current = {
        lost,
        answer(go) {
          lostComments.current = null;
          resolve(go);
        },
      };
    });
  });
  asked = answered;
  return answered;
}

/** Answers no to the question open and to those that wait: another workspace
 * opens (#518), and they are about files of the one left. */
export function letNoneGo() {
  left += 1;
  lostComments.current?.answer(false);
}

/** Why an edit was not made: `lost` may not go. */
export function keptComments(lost: LostComments[]): string {
  return `Nothing was saved: the change would remove ${lostWords(lost)}.`;
}

/** Why a form was not saved, for the line under it: `why` alone where it
 * says so itself (`keptComments`, and some of the core's reasons). */
export function notSaved(why: string): string {
  return /\bnothing was saved\b/i.test(why)
    ? why.charAt(0).toUpperCase() + why.slice(1)
    : `Not saved: ${why}`;
}

/** `lost` in words: `a comment from r1.yaml`, `3 comments from 2 files`. */
export function lostWords(lost: LostComments[]): string {
  const count = lost.reduce((sum, { comments }) => sum + comments.length, 0);
  return (
    (count === 1 ? "a comment" : `${count} comments`) +
    ` from ${lost.length === 1 ? lost[0].file : `${lost.length} files`}`
  );
}
