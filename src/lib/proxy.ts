// A host's proxy setting (#127), as the host editor checks it and the
// details sheet shows it. The core checks the setting again
// (`ProxySetting::parse`): this only says beforehand what it would. The
// session header shows the proxy the core's target goes through
// (`SessionRecord.proxy`), not this.

import type { EffectiveSettings } from "./workspace";

const RULE =
  "The proxy must be socks5://host:port, http://host:port or off (a login goes in Proxy login).";

/** Why `value` cannot be a proxy setting; null when it can (or is empty). */
export function proxyProblem(value: string): string | null {
  const text = value.trim();
  if (text === "" || /^off$/i.test(text)) return null;
  const match = /^([a-z0-9]+):\/\/(.*)$/i.exec(text);
  if (!match) return RULE;
  const scheme = match[1].toLowerCase();
  if (scheme === "https")
    return "An https:// proxy (TLS to the proxy) is not supported: use socks5:// or http://.";
  if (scheme !== "socks5" && scheme !== "http") return RULE;
  const rest = match[2].replace(/\/$/, "");
  if (rest.includes("@"))
    return "A proxy's login is never written in the workspace: name a secret in Proxy login.";
  const place = /^(?:\[([0-9a-f:.]+)\]|([^:/?#\s[\]]+)):(\d+)$/i.exec(rest);
  if (!place) return RULE;
  const port = Number(place[3]);
  if (!Number.isInteger(port) || port < 1 || port > 65535)
    return "The proxy's port must be a number from 1 to 65535.";
  return null;
}

const COMMAND_RULE =
  "A proxy command is a program (a full path, or a name on the PATH) and its arguments, " +
  "with %h, %p and %r for the host, port and user, and quotes around an argument with spaces.";

/** What a shell would treat specially: refused in a proxy command. */
const SHELL_CHARACTERS = "|&;<>()$`^!";

/**
 * Why `value` cannot be a `proxy_command` setting (#127); null when it can
 * (or is empty). The core checks it again (`ProxyCommandSpec::parse`) and
 * never runs it in a shell: this only says beforehand what it would.
 */
export function proxyCommandProblem(value: string): string | null {
  const text = value.trim();
  if (text === "") return null;
  const words: string[] = [];
  let word = "";
  let inWord = false;
  let quote: string | null = null;
  for (const c of text) {
    if (/[\u0000-\u001f\u007f-\u009f]/.test(c))
      return "A proxy command holds no line break or control character.";
    if (quote !== null && c === quote) {
      quote = null;
    } else if (quote === null && (c === '"' || c === "'")) {
      quote = c;
      inWord = true;
    } else if (quote === null && /\s/.test(c)) {
      if (inWord) words.push(word);
      word = "";
      inWord = false;
    } else {
      if (SHELL_CHARACTERS.includes(c))
        return `A proxy command never runs in a shell, so ${c} is refused.`;
      word += c;
      inWord = true;
    }
  }
  if (quote !== null)
    return "The proxy command has a quote that is not closed.";
  if (inWord) words.push(word);
  const [program, ...args] = words;
  if (!program) return COMMAND_RULE;
  if (program.includes("%"))
    return "The program is written as it is: %h, %p and %r go in its arguments.";
  const absolute = /^(?:\/|[a-z]:[\\/]|\\\\)/i.test(program);
  if (!absolute && /[\\/]/.test(program))
    return "Write the program's full path, or a bare name found on the PATH.";
  for (const arg of args) {
    const unknown = /%([^hpr%]|$)/.exec(arg.replace(/%[hpr%]/g, ""));
    if (unknown)
      return "Only %h (the host), %p (its port), %r (the user) and %% (a %) are known.";
  }
  return null;
}

/**
 * The proxy the host's own connection goes through, as its settings say
 * (`effective`); null when none is set or it is `off`. A proxy command
 * is `command` and the command, as the core says it. Behind a jump host
 * it is not used: the first jump host's own proxy carries the way.
 */
export function proxyOf(effective: EffectiveSettings | null): string | null {
  const proxy = effective?.proxy?.value;
  if (proxy) return /^off$/i.test(proxy.trim()) ? null : proxy;
  const command = effective?.proxy_command?.value;
  return command ? `command ${command}` : null;
}
