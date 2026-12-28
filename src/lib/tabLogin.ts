// The login of a tab that connects to a host by itself (Files, Port
// forwards): whether the host's stored profile logs in, or a username and
// password are typed in the tab, the form that asks for them, and the yes to
// a new address for them. The core keeps a typed login to connect again
// (`kept_login.rs`); the page knows only that it does.

import {
  acceptLoginAddress,
  addressChangeText,
  hostLogin,
  withheldText,
  type AddressChanges,
} from "./credentials";
import type { LoginPrompt } from "./session";
import { visible } from "./visible";
import type { WorkspaceRoot } from "./madeFor";

/** A login typed in the tab. */
export type TypedLogin = { username: string; password: string };

/** Why a tab must ask for the login of the workspace's `host` over SSH
 * (`why`: null when the host simply has no profile), or null when its stored
 * profile logs in. Throws why the host is not connected to at all. */
export async function loginToType(
  workspace: WorkspaceRoot,
  host: string,
): Promise<{ why: string | null } | null> {
  const login = await hostLogin(workspace, host, "ssh");
  switch (login.kind) {
    case "profile":
      return null;
    case "notSetUp":
      return {
        why: `The profile ${login.profile} is not set up on this computer.`,
      };
    case "withheld":
      return { why: withheldText(login) };
    case "moved":
      return {
        why: `${visible(login.changes.map(addressChangeText).join("; "))}: its stored password is not sent to a new address from here. Type the login, or connect to it from the Hosts view to confirm the address.`,
      };
    case "unreadable":
      // Nothing to log in to: the tab says why instead (#620).
      throw login.reason;
    default:
      return { why: null };
  }
}

/** The tab's own login form for the host named `name`, not a question of
 * the core: its id, 0, is never one the core gives (they start at 1). */
export const loginForm = (name: string, why: string | null): LoginPrompt => ({
  id: 0,
  name: `Log in to ${name}`,
  instructions: why ?? "",
  questions: [
    { text: "Username", echo: true },
    { text: "Password", echo: false },
  ],
  // The app's own question (#345).
  device: null,
  sentTo: { host: name },
});

/** What was typed in `loginForm`. */
export const typedLogin = ([username, password]: string[]): TypedLogin => ({
  username: username ?? "",
  password: password ?? "",
});

/** The user said yes to the addresses `asked` for connecting again with a
 * typed login. The yes to the typed one is for this connection only (it is
 * given to it as `confirmed`); a jump host's stored one is kept, as from a
 * terminal. */
export async function acceptForTab(
  workspace: WorkspaceRoot,
  asked: AddressChanges,
) {
  if (asked.changes.some((change) => change.profile))
    await acceptLoginAddress(workspace, asked);
}
