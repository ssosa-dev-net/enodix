// One way to write a moment, everywhere it is shown: the order sorts, no
// language reads the day as the month, and a backup's version, a run and a
// file on a device can be compared at a glance.

const pad = (value: number) => String(value).padStart(2, "0");

/** `date` in this computer's time, as `2026-12-27 05:54:39`. */
export function dateTimeText(date: Date): string {
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
  );
}

/** Its time of day alone, as `05:54:39`. */
export function timeOfDay(date: Date): string {
  return dateTimeText(date).slice(11);
}
