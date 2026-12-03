// The proxy a host's first hop goes through (#127), as the host editor
// checks it and the session header shows it. The core checks the setting
// again (`ProxySetting::parse`): this only says beforehand what it would.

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

/**
 * The proxy the host's own connection goes through, as its settings say
 * (`effective`); null when none is set or it is `off`. Behind a jump
 * host, it carries the connection to the first jump host.
 */
export function proxyOf(effective: EffectiveSettings | null): string | null {
  const proxy = effective?.proxy?.value;
  return proxy && !/^off$/i.test(proxy.trim()) ? proxy : null;
}
