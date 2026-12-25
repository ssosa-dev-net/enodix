/** What a login has `said` so far with `text` after it: it may say more than
 * one thing, such as which of its hosts took an RSA key with SHA-1 only
 * (#497), and none hides another. */
export function saidToo(said: string | null, text: string): string {
  if (!said) return text;
  return said.includes(text) ? said : `${said}; ${text}`;
}
