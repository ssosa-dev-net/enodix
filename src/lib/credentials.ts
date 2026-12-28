// The interface's view of the core's credential profiles. Secrets go to the
// core when a profile is saved and never come back: the interface only
// sees what a profile is, not what it holds.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { open } from "@tauri-apps/plugin-dialog";
import type { ManagedSecrets } from "./secretManagers";
import { visible } from "./visible";
import type { Protocol } from "./workspace";
import { hostSavesDone } from "./hostSaves";
import type { WorkspaceRoot } from "./madeFor";

/** A stored profile, without its secrets. */
export interface ProfileSummary {
  name: string;
  username: string;
  auth:
    | { kind: "password" }
    | { kind: "private_key"; key_file: string; has_passphrase: boolean }
    | { kind: "agent"; key: string | null; only_this_key: boolean };
  has_enable_secret: boolean;
  /** Where its secrets are, for those a secret manager keeps (#177);
   * absent: all are kept on this computer. */
  managed?: ManagedSecrets;
}

export interface ProfilesView {
  /** The stored profiles, by name. */
  profiles: ProfileSummary[];
  /** Profile names the workspace uses that are not set up here. */
  missing: string[];
  /** The names of the workspace's named secrets; values never come back. */
  secrets: string[];
  /**
   * Those marked as proxy logins on this computer (#344): only these are
   * ever sent to the proxy a host names.
   */
  proxy_logins: string[];
  /** Nothing can be stored until the vault is turned on: no keychain, or a
   * policy that requires the vault. */
  needs_vault: boolean;
  /**
   * Why there is no keychain (on Linux, no Secret Service in this session),
   * said in the Logins view; null when there is one.
   */
  no_keychain: string | null;
}

/**
 * A profile as entered. A secret left null keeps the stored one; an empty
 * passphrase or enable secret removes it.
 */
export interface ProfileDraft {
  name: string;
  username: string;
  auth:
    | { kind: "password"; password: string | null }
    | { kind: "private_key"; key_file: string; passphrase: string | null }
    /** `key`: the agent's key to try first (or alone with `only_this_key`),
     * by fingerprint or comment; null tries them all (#122). */
    | { kind: "agent"; key: string | null; only_this_key: boolean };
  enable_secret: string | null;
}

/** A key the SSH agent holds (#122). */
export interface AgentKey {
  /** `SHA256:...`; a certificate's is its key's. */
  fingerprint: string;
  algorithm: string;
  /** What the agent keeps with the key; may be empty. */
  comment: string;
  certificate: boolean;
}

/** The keys of the SSH agent on this computer; rejects with why none could
 * be listed (no agent running, say). */
export function listAgentKeys() {
  return invoke<AgentKey[]>("agent_keys");
}

/** How a host logs in. */
export type HostLogin =
  | { kind: "profile"; profile: string; username: string }
  | { kind: "notSetUp"; profile: string }
  /** Its profile is stored here and not used now, for the reason `why`: a
   * username and password can be typed. */
  | { kind: "withheld"; profile: string; why: string }
  | { kind: "prompt" }
  /** Over telnet: connect at once; the device asks in the terminal. */
  | { kind: "telnet" }
  /** Over raw TCP: connect at once; nothing is answered. */
  | { kind: "raw" }
  /** On its serial console: connect at once, as for telnet. */
  | { kind: "serial" }
  /** The host (or a jump host on the way) is at another address than its
   * stored password last went to on this computer (#93): ask before
   * anything is sent, then `acceptLoginAddress` and ask again. */
  | ({ kind: "moved" } & AddressChanges)
  /** Its jump host or proxy is set but cannot be read (#620): nothing
   * connects, and no login is asked for. */
  | { kind: "unreadable"; reason: string };

/** Why the host's profile `login` is not used, for the form that asks for a
 * username and password instead. */
export const withheldText = (login: { profile: string; why: string }) =>
  `The credential profile ${login.profile} is not used: ${login.why}. You can type a login meanwhile.`;

/** An address and port a host is reached at. */
export interface LoginPlace {
  address: string;
  port: number;
  /** The proxy the first hop goes through (#127); absent: none. */
  via?: string | null;
  /** Over TLS (telnet over TLS, #343); absent: not. */
  tls?: boolean;
  /** The jump hosts on the way of a telnet login in clear, in order;
   * absent: not compared, or not recorded. */
  jumps?: string[] | null;
}

/** The ways a stored login goes. */
export type LoginWay = "ssh" | "telnet" | "serial" | "proxy";

/** A stored login that would go somewhere, or with something, other than
 * when it last went on this computer (#93, #343): another address, port,
 * proxy or way, TLS turned off, another profile, or a host this computer
 * has not seen before. */
export interface AddressChange {
  host: string;
  name: string;
  profile: string;
  /** Where it last went; null: never, a host new on this computer. */
  was: LoginPlace | null;
  now: LoginPlace;
  /** A stored password (or enable secret) would go there. */
  sendsSecret: boolean;
  jumpHost: boolean;
  /** How the login goes: over SSH, or a telnet or serial login answered
   * from the profile (#131; the place of a serial one is its port), or a
   * proxy login (#127: `name` is the secret, the place the proxy). */
  way?: LoginWay;
  /** The way it went before, when another one (#343). */
  wasWay?: LoginWay | null;
  /** Another profile than the one that went there (#343). */
  profileChanged?: boolean;
  /** That one, when it was recorded. */
  wasProfile?: string | null;
  /** `was` and `wasProfile` are what the host was when this computer first
   * saw it (#343): nothing has gone to it yet. */
  wasSighted?: boolean;
  /** Where it was, but it moved there while its login sent no secret, so
   * nobody was asked; now it would. */
  firstSecret?: boolean;
}

/** Whether both record the jump hosts on the way, and they differ. */
export const otherJumps = (was: LoginPlace, now: LoginPlace) =>
  Boolean(was.jumps && now.jumps) &&
  was.jumps!.join("\n").toLowerCase() !== now.jumps!.join("\n").toLowerCase();

/** The changes a login to `host` waits on (#93). */
export interface AddressChanges {
  host: string;
  changes: AddressChange[];
}

/** `address` with its host name in the letters of the internet's own names
 * after it, if it has others: one may look like a letter it is not. */
function inPlainLetters(address: string): string {
  const other = /[^\u0000-\u007F]/;
  if (!other.test(address)) return address;
  const names = address
    .split(/[\s/:@[\]]/)
    .filter((name) => other.test(name))
    .map((name) => {
      try {
        return new URL(`http://${name}/`).hostname;
      } catch {
        return "no valid host name";
      }
    });
  return `${address} (in plain letters ${names.join(", ")})`;
}

/** How `place` reached `way` reads, as the core says it. */
function placeText(
  place: LoginPlace,
  way: LoginWay,
  ports: boolean,
  ways: boolean,
  tls: boolean,
): string {
  if (way === "serial") return `the serial port ${place.address}`;
  let at = inPlainLetters(place.address);
  if (ports) at += ` port ${place.port}`;
  if (tls) at += place.tls ? " over TLS" : " in clear";
  if (ways) at = `over ${way === "telnet" ? "telnet" : "SSH"} at ${at}`;
  return at;
}

/** What `place` is reached through, as the core says it; "" for nothing. */
function throughText(place: LoginPlace, jumps: boolean, proxies: boolean) {
  const through: string[] = [];
  if (jumps && place.jumps?.length)
    through.push(
      `the jump host${place.jumps.length > 1 ? "s" : ""} ${place.jumps.map(inPlainLetters).join(", ")}`,
    );
  if (proxies && place.via)
    through.push(`the proxy ${inPlainLetters(place.via)}`);
  return through.length > 0 ? ` through ${through.join(" and ")}` : "";
}

/** How the place of a host not seen before reads, as the core says it. */
function newPlaceText(place: LoginPlace, way: LoginWay): string {
  let at = placeText(place, way, place.port !== 22, false, false);
  if (way === "telnet")
    at += place.tls ? " over telnet with TLS" : " over telnet in clear";
  return at + throughText(place, true, true);
}

/** "r1 was 10.0.0.1 and is now 203.0.113.9", as the core says it. */
export function addressChangeText(change: AddressChange): string {
  const kind = change.jumpHost ? "the jump host " : "";
  const way = change.way ?? "ssh";
  const was = change.was;
  if (!was && way === "proxy")
    return `the proxy login ${change.name} has not gone to a proxy from this computer before and would now go to the proxy ${inPlainLetters(change.now.address)}`;
  if (!was)
    return `${kind}${change.name} at ${newPlaceText(change.now, way)} is new on this computer: the login of the profile ${change.profile} has not gone to it from here before`;
  if (way === "proxy")
    return `the proxy login ${change.name} went to the proxy ${inPlainLetters(was.address)} and would now go to the proxy ${inPlainLetters(change.now.address)}`;
  const wasWay = change.wasWay ?? way;
  const ways = wasWay !== way;
  const ports = ways || was.port !== change.now.port || change.now.port !== 22;
  const via = (place: LoginPlace) => place.via?.trim().toLowerCase() ?? null;
  const proxies = via(was) !== via(change.now);
  const tls = Boolean(was.tls) !== Boolean(change.now.tls);
  const jumps = otherJumps(was, change.now);
  const place = (place: LoginPlace, way: LoginWay) => {
    const at = placeText(place, way, ports, ways, tls);
    const through = throughText(place, jumps, proxies);
    return at + (through || (proxies || jumps ? " directly" : ""));
  };
  const same =
    was.port === change.now.port &&
    !tls &&
    !proxies &&
    !jumps &&
    was.address.trim().toLowerCase() ===
      change.now.address.trim().toLowerCase();
  const moved = ways || !same;
  const first = change.wasSighted ? " when this computer first saw it" : "";
  let text = moved
    ? `${kind}${change.name} was ${place(was, wasWay)}${first} and is now ${place(change.now, way)}`
    : "";
  if (!change.profileChanged)
    return change.firstSecret && !moved
      ? `${kind}${change.name} at ${place(change.now, way)} was not confirmed when it changed, as its login sent no secret then, and would now be sent one of the profile ${change.profile}`
      : text;
  const who = moved
    ? "; it"
    : `${kind}${change.name} at ${place(change.now, way)}`;
  if (change.wasSighted) {
    const named = change.wasProfile
      ? `the profile ${change.wasProfile}`
      : "no profile";
    return `${text}${who} named ${named}${moved ? " then" : first} and would now be sent the login of the profile ${change.profile}`;
  }
  text += change.wasProfile
    ? `${who} logged in with the profile ${change.wasProfile} and would now be sent the login of the profile ${change.profile}`
    : `${who} would now be sent the login of the profile ${change.profile}, and the profile it logged in with before was not recorded on this computer`;
  return text;
}

/** The user confirmed the new addresses they were shown, of the open
 * workspace's host `asked.host` and its jump hosts: their stored logins go
 * there from now on (#93). Refused if the workspace moved one since. */
export function acceptLoginAddress(
  workspace: WorkspaceRoot,
  asked: AddressChanges,
) {
  return invoke<void>("login_address_accept", {
    workspace,
    id: asked.host,
    changes: asked.changes,
  });
}

/** Every stored login of the open workspace that waits for the user's
 * yes (#343): hosts new on this computer, moved ones, another profile,
 * another way, TLS turned off. */
export function loginsWaiting() {
  return invoke<AddressChange[]>("logins_waiting");
}

/** The user said yes to the waiting logins `changes` they were shown:
 * each still as shown goes there from now on. Returns those still waiting. */
export function acceptLogins(
  workspace: WorkspaceRoot,
  changes: AddressChange[],
) {
  return invoke<AddressChange[]>("logins_accept", { workspace, changes });
}

/** Whether the open workspace's folder may use the credential profiles
 * stored under its identifier on this computer (#93). */
export type FolderAccess =
  { kind: "approved" } | { kind: "unapproved"; id: string; approved: string[] };

export function folderAccess() {
  return invoke<FolderAccess>("workspace_folder_access");
}

/** The user said yes: the open workspace's folder may use them (#93), those
 * of the identifier `id` the card named. Refused if it has another by now. */
export function approveFolder(workspace: WorkspaceRoot, id: string) {
  return invoke<void>("workspace_folder_approve", { workspace, id });
}

export function listProfiles() {
  return invoke<ProfilesView>("profiles_list");
}

/** Creates a profile, or changes the one called `previous`. */
export function saveProfile(
  workspace: WorkspaceRoot,
  previous: string | null,
  draft: ProfileDraft,
  managed: ManagedSecrets,
) {
  return invoke<ProfilesView>("profile_save", {
    workspace,
    previous,
    draft,
    managed,
  });
}

export function deleteProfile(workspace: WorkspaceRoot, name: string) {
  return invoke<ProfilesView>("profile_delete", { workspace, name });
}

/**
 * Adds a named secret, or (`replace`) gives the one called `name` a new
 * value. The value goes to the core and is never sent back.
 */
export function saveSecret(
  workspace: WorkspaceRoot,
  name: string,
  value: string,
  replace: boolean,
  proxyLogin = false,
) {
  return invoke<ProfilesView>("secret_save", {
    workspace,
    name,
    value,
    replace,
    proxyLogin,
  });
}

/**
 * Marks the secret `name` as a proxy login, or no longer (#344): only a
 * marked secret is sent to the proxy a host's `proxy_login` names it for.
 */
export function markProxyLogin(
  workspace: WorkspaceRoot,
  name: string,
  proxyLogin: boolean,
) {
  return invoke<ProfilesView>("secret_proxy_login", {
    workspace,
    name,
    proxyLogin,
  });
}

export function deleteSecret(workspace: WorkspaceRoot, name: string) {
  return invoke<ProfilesView>("secret_delete", { workspace, name });
}

/**
 * How the host logs in over `protocol`, or over its own protocol setting
 * if none is given.
 */
export async function hostLogin(
  workspace: WorkspaceRoot,
  id: string,
  protocol: Protocol | null = null,
) {
  await hostSavesDone();
  return invoke<HostLogin>("host_login", { workspace, id, protocol });
}

/** Asks the user for a private key file; null if they cancel. */
export async function pickKeyFile(): Promise<string | null> {
  const file = await open({ title: "Choose a private key file" });
  return typeof file === "string" ? file : null;
}

/** One request the credential agent was asked (#95), newest first. */
export interface AgentRequest {
  /** When, in milliseconds since 1970. */
  atMs: number;
  /** `tunnel`: a job's script asked for tunnels to its hosts (#125).
   * `session`: a script asked for, or uses, a session open in the app
   * (#484). */
  kind: "profile" | "secret" | "tunnel" | "session";
  /** The workspace's credential scope it was asked in. */
  scope: string;
  /** The profile's or the secret's; for tunnels, the hosts and what they
   * were opened through; for sessions, their hosts, empty when the app
   * knows no such session. */
  name: string;
  /** The asking program's file, if the system says. */
  program: string | null;
  process: number | null;
  /** The job it was answered for, or whose token it showed (its script). */
  job: string | null;
  /** The asker was outside every job (or showed a job's token from
   * outside that job): what the app shows at once. */
  outside: boolean;
  /** Why it was refused, or null: it was answered. */
  refused: string | null;
  /** Whether something was handed out (an answer of nothing is not: a
   * name that is not there). */
  found: boolean;
  /** How many times: the same requests that handed nothing out are kept
   * as one. */
  count: number;
  /** What a script did so far in the session it was let into (empty for
   * every other request). */
  uses: ("read" | "typed")[];
}

/** What the request got, for the user. */
export function outcome(request: AgentRequest): string {
  if (request.refused !== null) return `refused: ${request.refused}`;
  if (!request.found) return "nothing there";
  if (request.kind === "session") {
    const done = request.uses.join(" and ");
    return done ? `let in, it ${done} there` : "let in";
  }
  return request.kind === "tunnel" ? "opened" : "given";
}

/** The event the shell sends for each request the agent is asked. */
export const AGENT_REQUEST_EVENT = "credential-agent-request";

/** What the credential agent was asked lately, newest first. */
export function agentRequests() {
  return invoke<AgentRequest[]>("credential_agent_requests");
}

/** Calls `heard` with each request the credential agent is asked from now
 * on; resolves to the function that stops listening. */
export function onAgentRequest(heard: (request: AgentRequest) => void) {
  return listen<AgentRequest>(AGENT_REQUEST_EVENT, (event) =>
    heard(event.payload),
  );
}

/** The program's file name, without its folder. */
export function programName(request: AgentRequest): string {
  if (!request.program) {
    return request.process === null
      ? "A program"
      : `Process ${request.process}`;
  }
  // Invisible and direction-changing characters written out, as on the
  // question card.
  return visible(request.program.split(/[\\/]/).pop() || request.program);
}

/** What was asked, for the user: `the profile lab`. */
export function askedFor(request: AgentRequest): string {
  if (request.kind === "session" && !request.name) return "an open session";
  const what = {
    profile: "the profile",
    secret: "the secret",
    tunnel: "tunnels to",
    session: "an open session to",
  }[request.kind];
  return `${what} ${visible(request.name)}`;
}

/** A question about a program outside every job (#95): it gets nothing
 * of the open workspace before the user says yes. */
export interface AgentQuestion {
  id: number;
  /** The program's file, as the system says (not a name it gives). */
  program: string;
  process: number | null;
  /** The program that started the asker (or the asker itself) as the
   * system reports it, or null: shown to the user, never trusted (a
   * program can name another as its parent). */
  caller: string | null;
  callerProcess: number | null;
  scope: string;
  kind: "profile" | "secret";
  name: string;
  atMs: number;
}

/** The event the shell sends for each new question. */
export const AGENT_QUESTION_EVENT = "credential-agent-question";

/** The event the shell sends with a question's id when it closed
 * unanswered (its time passed). */
export const AGENT_QUESTION_CLOSED_EVENT = "credential-agent-question-closed";

/** Calls `closed` with the id of each question that closed unanswered. */
export function onAgentQuestionClosed(closed: (id: number) => void) {
  return getCurrentWebviewWindow().listen<number>(
    AGENT_QUESTION_CLOSED_EVENT,
    (event) => closed(event.payload),
  );
}

/** A yes the user gave that still holds: the program it was handed to
 * keeps a key (an approval) that answers it with no question, in that
 * workspace, until it is taken back, the app closes or `untilMs`. */
export interface AgentDecision {
  id: number;
  program: string;
  process: number | null;
  /** What started it, as the system reported it (information only). */
  caller: string | null;
  scope: string;
  atMs: number;
  untilMs: number;
}

/** The yeses that still hold. */
export function agentDecisions() {
  return invoke<AgentDecision[]>("credential_agent_decisions");
}

/** Takes back the yes `id`: its key is worth nothing from now on, and the
 * program is asked again. */
export function forgetAgentDecision(id: number) {
  return invoke<boolean>("credential_agent_forget", { id });
}

/** The questions waiting for the user. */
export function agentQuestions() {
  return invoke<AgentQuestion[]>("credential_agent_questions");
}

/** The user's answer: `allow` the program until the app closes, or not. */
export function answerAgentQuestion(id: number, allow: boolean) {
  return invoke<boolean>("credential_agent_answer", { id, allow });
}

/** Calls `heard` with each new question; resolves to the function that
 * stops listening. */
export function onAgentQuestion(heard: (question: AgentQuestion) => void) {
  return getCurrentWebviewWindow().listen<AgentQuestion>(
    AGENT_QUESTION_EVENT,
    (event) => heard(event.payload),
  );
}

/** Whether this is the main window: the one the questions are put in. */
export function isMainWindow(): boolean {
  return getCurrentWebviewWindow().label === "main";
}
