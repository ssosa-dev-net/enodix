// The interface's view of the core's credential profiles. Secrets go to the
// core when a profile is saved and never come back: the interface only
// sees what a profile is, not what it holds.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { open } from "@tauri-apps/plugin-dialog";
import { visible } from "./visible";
import type { Protocol } from "./workspace";

/** A stored profile, without its secrets. */
export interface ProfileSummary {
  name: string;
  username: string;
  auth:
    | { kind: "password" }
    | { kind: "private_key"; key_file: string; has_passphrase: boolean }
    | { kind: "agent"; key: string | null; only_this_key: boolean };
  has_enable_secret: boolean;
}

export interface ProfilesView {
  /** The stored profiles, by name. */
  profiles: ProfileSummary[];
  /** Profile names the workspace uses that are not set up here. */
  missing: string[];
  /** The names of the workspace's named secrets; values never come back. */
  secrets: string[];
  /** Nothing can be stored until the vault is turned on (no keychain). */
  needs_vault: boolean;
  /**
   * Why there is no keychain (on Linux, no Secret Service in this session),
   * said in the Credentials view; null when there is one.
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
  | ({ kind: "moved" } & AddressChanges);

/** An address and port a host is reached at. */
export interface LoginPlace {
  address: string;
  port: number;
  /** The proxy the first hop goes through (#127); absent: none. */
  via?: string | null;
}

/** A host whose address differs from the one its credential profile last
 * logged in at on this computer (#93). */
export interface AddressChange {
  host: string;
  name: string;
  profile: string;
  was: LoginPlace;
  now: LoginPlace;
  /** A stored password (or enable secret) would go there. */
  sendsSecret: boolean;
  jumpHost: boolean;
  /** How the login goes: over SSH, or a telnet or serial login answered
   * from the profile (#131; the place of a serial one is its port), or a
   * proxy login (#127: `name` is the secret, the place the proxy). */
  way?: "ssh" | "telnet" | "serial" | "proxy";
}

/** The changes a login to `host` waits on (#93). */
export interface AddressChanges {
  host: string;
  changes: AddressChange[];
}

/** "r1 was 10.0.0.1 and is now 203.0.113.9", as the core says it. */
export function addressChangeText(change: AddressChange): string {
  if (change.way === "proxy")
    return `the proxy login ${change.name} went to the proxy ${change.was.address} and would now go to the proxy ${change.now.address}`;
  const ports = change.was.port !== change.now.port || change.now.port !== 22;
  const via = (place: LoginPlace) => place.via?.trim().toLowerCase() ?? null;
  const proxies = via(change.was) !== via(change.now);
  const at = (place: LoginPlace) =>
    change.way === "serial"
      ? `the serial port ${place.address}`
      : ports
        ? `${place.address} port ${place.port}`
        : place.address;
  const place = (place: LoginPlace) =>
    !proxies
      ? at(place)
      : place.via
        ? `${at(place)} through the proxy ${place.via}`
        : `${at(place)} directly`;
  const kind = change.jumpHost ? "the jump host " : "";
  return `${kind}${change.name} was ${place(change.was)} and is now ${place(change.now)}`;
}

/** The user confirmed the new addresses they were shown, of the open
 * workspace's host `asked.host` and its jump hosts: their stored logins go
 * there from now on (#93). Refused if the workspace moved one since. */
export function acceptLoginAddress(asked: AddressChanges) {
  return invoke<void>("login_address_accept", {
    id: asked.host,
    changes: asked.changes,
  });
}

/** Whether the open workspace's folder may use the credential profiles
 * stored under its identifier on this computer (#93). */
export type FolderAccess =
  { kind: "approved" } | { kind: "unapproved"; id: string; approved: string[] };

export function folderAccess() {
  return invoke<FolderAccess>("workspace_folder_access");
}

/** The user said yes: the open workspace's folder may use them (#93). */
export function approveFolder() {
  return invoke<void>("workspace_folder_approve");
}

export function listProfiles() {
  return invoke<ProfilesView>("profiles_list");
}

/** Creates a profile, or changes the one called `previous`. */
export function saveProfile(previous: string | null, draft: ProfileDraft) {
  return invoke<ProfilesView>("profile_save", { previous, draft });
}

export function deleteProfile(name: string) {
  return invoke<ProfilesView>("profile_delete", { name });
}

/**
 * Adds a named secret, or (`replace`) gives the one called `name` a new
 * value. The value goes to the core and is never sent back.
 */
export function saveSecret(name: string, value: string, replace: boolean) {
  return invoke<ProfilesView>("secret_save", { name, value, replace });
}

export function deleteSecret(name: string) {
  return invoke<ProfilesView>("secret_delete", { name });
}

/**
 * How the host logs in over `protocol`, or over its own protocol setting
 * if none is given.
 */
export function hostLogin(id: string, protocol: Protocol | null = null) {
  return invoke<HostLogin>("host_login", { id, protocol });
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
  kind: "profile" | "secret";
  /** The workspace's credential scope it was asked in. */
  scope: string;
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
}

/** What the request got, for the user. */
export function outcome(request: AgentRequest): string {
  if (request.refused !== null) return `refused: ${request.refused}`;
  return request.found ? "given" : "nothing there";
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
  return `the ${request.kind === "profile" ? "profile" : "secret"} ${visible(request.name)}`;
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
