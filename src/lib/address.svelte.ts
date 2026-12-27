// An address typed in the palette that no host of the workspace has: quick
// connect opens with it.

const IPV4 = /^\d{1,3}(\.\d{1,3}){3}$/;
const IPV6 = /^[0-9a-f]{0,4}(:[0-9a-f]{0,4}){2,7}(%\w+)?$/i;
const NAME =
  /^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/i;

/** Whether `text` is an IP address or a name with a dot in it, as DNS
 * names have (a single word is more often a host's name mistyped). */
export function looksLikeAddress(text: string): boolean {
  if (IPV4.test(text)) return text.split(".").every((part) => +part <= 255);
  // Four numbers or fewer with dots are an address half typed.
  if (/^[\d.]+$/.test(text)) return false;
  return IPV6.test(text) || NAME.test(text);
}

/** The address quick connect starts with, once. */
export const quickAddress = $state<{ value: string | null }>({ value: null });
