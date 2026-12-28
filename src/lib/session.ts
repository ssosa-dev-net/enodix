// The interface's view of the core's session interface: bytes in, bytes out,
// resize, close and state changes. Everything here is a call into the Tauri
// shell, which forwards to the core.

import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AddressChange, AddressChanges } from "./credentials";
import type { GitOutcome, Shrunk } from "./jobs";
import { hostSavesDone } from "./hostSaves";
import { preferencesSaved } from "./preferences.svelte";
import {
  adoptSessionJumps,
  sessionJumpsFollowed,
  type SharedJumpUse,
} from "./jumps.svelte";
import type { TabId } from "./layout";
import type { InputOrigin } from "./terminalInput";
import { visible } from "./visible";
import type {
  FlowControl,
  Parity,
  PasteSafety,
  PlatformInUse,
  Role,
  TerminalType,
} from "./workspace";
import type { WorkspaceRoot } from "./madeFor";

/** How a quick SSH connection logs in (#132): the password typed, a private
 * key file (its passphrase is asked for while connecting), or the keys the
 * system's SSH agent holds. */
export type QuickLogin =
  | { kind: "password"; password: string }
  | { kind: "key"; keyFile: string }
  | { kind: "agent" };

/** What the quick-connect form gives: a device that is not in the
 * inventory, by SSH or telnet. `jumpHost` is the id of a host of the
 * workspace at `workspace` (null without one). */
export type QuickConnectTarget =
  | {
      protocol: "ssh";
      host: string;
      port: number;
      username: string;
      login: QuickLogin;
      jumpHost: string | null;
      workspace: WorkspaceRoot | null;
      legacyCrypto: boolean;
      terminalType: TerminalType;
    }
  | {
      protocol: "telnet";
      host: string;
      port: number;
      jumpHost: string | null;
      workspace: WorkspaceRoot | null;
      terminalType: TerminalType;
    };

/** Serial line parameters; the default is 9600 8N1, no flow control. */
export interface SerialParameters {
  baudRate: number;
  dataBits: number;
  parity: Parity;
  stopBits: number;
  flowControl: FlowControl;
}

export const DEFAULT_SERIAL_PARAMETERS: SerialParameters = {
  baudRate: 9600,
  dataBits: 8,
  parity: "none",
  stopBits: 1,
  flowControl: "none",
};

/** A serial port this computer has. */
export interface SerialPortInfo {
  /** What to open it by, such as `COM3`. */
  name: string;
  /** The adapter, as its driver names it; may be empty. */
  description: string;
}

/** The serial ports there are now, in port order. */
export function serialPorts(): Promise<SerialPortInfo[]> {
  return invoke<SerialPortInfo[]>("serial_ports");
}

/** A shell on this computer is the one session that is not a device. */
export type Transport = "ssh" | "telnet" | "raw" | "serial" | "local";

/** A shell this computer can open as a local session. */
export interface LocalShell {
  /** What the preference and `ConnectTarget` name it by. */
  id: string;
  /** What to show: `PowerShell`, `Ubuntu (WSL)`. */
  name: string;
  /** For one of the user's own (#210), what it runs; null for a shell the
   * computer has by itself. `arguments` is as they would be typed. */
  own: { program: string; arguments: string } | null;
}

/** The shells this computer has; the first is what an unset preference
 * opens, the user's own come last. Shown from `localShells.svelte.ts`. */
export function localShells(): Promise<LocalShell[]> {
  return invoke<LocalShell[]>("local_shell_list");
}

/** Why the user's own shell `name` cannot be opened now; null when it can.
 * Slow for a program on a network that does not answer. */
export function ownShellProblem(name: string): Promise<string | null> {
  return invoke<string | null>("own_shell_problem", { name });
}

/** What a session connects to. A host is one of the workspace at
 * `workspace`, the one it was chosen in: refused while another is open,
 * which can have the same id for another device (#518). */
export type ConnectTarget =
  | (Extract<QuickConnectTarget, { protocol: "ssh" }> & { kind: "quick" })
  | (Extract<QuickConnectTarget, { protocol: "telnet" }> & {
      kind: "quickTelnet";
    })
  | {
      kind: "host";
      workspace: WorkspaceRoot;
      /** The host's id in that workspace. */
      id: string;
      /** What the user typed; null logs in with the host's profile. */
      credentials: { username: string; password: string } | null;
      /** Where the form that asked for them said they go: refused if the
       * host is at another address by now. The port once it was known. */
      shown?: { address: string; port: number | null };
    }
  /** A host by telnet, whatever its protocol. */
  | { kind: "telnet"; workspace: WorkspaceRoot; id: string }
  /** A host over raw TCP, whatever its protocol. */
  | { kind: "raw"; workspace: WorkspaceRoot; id: string }
  /** A host on its serial console. */
  | { kind: "serial"; workspace: WorkspaceRoot; id: string }
  /** Any serial port, without an inventory host. */
  | { kind: "quickSerial"; port: string; parameters: SerialParameters }
  /** A shell on this computer: `shell` is one of `localShells`' ids, null
   * the one the preference names. */
  | { kind: "local"; shell: string | null }
  /** A host through the system's ssh client in a
   * local shell: for a device the app's own SSH cannot negotiate with.
   * Marked insecure in the header. */
  | { kind: "systemSsh"; workspace: WorkspaceRoot; id: string };

export interface TerminalSize {
  cols: number;
  rows: number;
}

export type SessionState =
  | {
      state: "connecting";
      /** Left out of a change of state. Otherwise what it now waits for,
       * in plain words (#413: the system ssh tab asking its client which
       * algorithms it supports), or null once that wait is over: the
       * state itself is not new then. */
      waiting?: string | null;
    }
  | {
      state: "connected";
      /** Whether this connection forwards the SSH agent (settled before it
       * connected). */
      agentForwarded: boolean;
    }
  | {
      state: "closed";
      reason: string;
      /** Logging in with a password might work (the SSH agent did not). */
      offersPasswordLogin: boolean;
      /** The algorithm negotiation failed; null for other failures. */
      negotiation: NegotiationFailure | null;
      /** What to check next, from the core (#116); null when the reason
       * says it, or for a session that ended rather than failed. */
      advice?: string | null;
      /** The next automatic try, from the core (#24): wait, reconnect. */
      retry?: { seconds: number; attempt: number; of: number } | null;
      /** The automatic tries ran out. */
      gaveUp?: boolean;
    };

export type AlgorithmKind = "keyExchange" | "hostKey" | "cipher" | "mac";

/** Algorithms per kind, as named on the wire. */
export interface AlgorithmLists {
  keyExchange: string[];
  hostKey: string[];
  cipher: string[];
  mac: string[];
}

/** The device had no algorithm in common with the session for some kind. */
export interface NegotiationFailure {
  /** The jump host that failed; null for the device. */
  jumpHost: string | null;
  /** The first kind nothing was in common for. */
  kind: AlgorithmKind;
  /** What the device (or jump host) offered. */
  offered: AlgorithmLists;
  /** What it calls its SSH software (`SSH-2.0-...`); null: not known. */
  version: string | null;
  /** Whether the session had the legacy-crypto switch on. */
  legacyCrypto: boolean;
  /** Turning the legacy-crypto switch on would help. */
  legacyCryptoWouldHelp: boolean;
  /** The kind nothing is supported for even with the switch on. */
  unsupported: AlgorithmKind | null;
  /** The size in bits of the group-exchange group the device sent and the
   * session refused (#83); null for a failure of another kind. */
  refusedGroupSize: number | null;
  /** The organisation's policy allows no outdated algorithms (#176):
   * neither Legacy crypto nor the system's ssh is a way to it. */
  notAllowed: boolean;
  /** Outdated algorithms would reach it, were they allowed. */
  needsOutdated: boolean;
}

/** The algorithms one connection of a session agreed on. */
export interface NegotiatedAlgorithms {
  /** The jump host this connection went to; null for the device. */
  jumpHost: string | null;
  keyExchange: string;
  hostKey: string;
  cipher: string;
  mac: string;
  /** The outdated (legacy-crypto) algorithms among these. */
  legacy: string[];
  /** Set when an RSA key signed the login with SHA-1 (#497). It works; a
   * coming release refuses it unless Legacy crypto is on ("allowed"), and
   * always where the organisation's policy forbids that ("notAllowed"). */
  sha1Login: "allowed" | "needsLegacyCrypto" | "notAllowed" | null;
}

/** Questions the server asks while logging in (keyboard-interactive). */
export interface LoginPrompt {
  /** Which prompt this is: the answer names it, and one meant for another
   * question is dropped in the core (#98). */
  id: number;
  /** A title; often empty. */
  name: string;
  /** What to tell the user first; often empty. */
  instructions: string;
  questions: { text: string; echo: boolean }[];
  /** Set when this asks for a private key's passphrase (#121): the answers
   * are then the passphrase and what to keep of it (`""`, `"session"` or
   * `"profile"`). */
  passphrase?: PassphraseAsk | null;
  /** Who wrote these questions, when a server did (#345): `name`,
   * `instructions` and the question texts are then its words, shown quoted
   * under a line the app writes. `null` only for the app's own questions;
   * a prompt that does not say is shown as a server's. */
  device?: AskingDevice | null;
  /** Where the answers go when they leave this computer (#345): the
   * server, for its own questions and the login the app asks for it;
   * `null` for a key's passphrase. */
  sentTo?: AskingDevice | null;
}

/** The server that wrote a login question, as the app names it (#345). */
export interface AskingDevice {
  /** The host connected to, as the target names it. */
  host: string;
  /** The jump host's name, when a jump host on the way asks. */
  jumpHost?: string | null;
}

/** An encrypted private key's passphrase being asked for. */
export interface PassphraseAsk {
  keyFile: string;
  /** The credential profile the key belongs to, if it comes from one. */
  profile?: string | null;
  /** Which try this is, from 1, of `attempts`. */
  attempt: number;
  attempts: number;
  /** The last passphrase given did not open the key. */
  wrong: boolean;
}

/** A host key as the user sees it. */
export interface HostKey {
  /** The key type, such as `ssh-ed25519`. */
  algorithm: string;
  /** `SHA256:` and base64, as OpenSSH shows it. */
  fingerprint: string;
}

/** The server presented a host key that is not trusted for it. */
export interface HostKeyQuestion {
  /** Which question this is: the decision names it (#98). */
  id: number;
  host: string;
  port: number;
  key: HostKey;
  /** The keys trusted until now; empty on the first connection, otherwise
   * the key has changed. */
  stored: HostKey[];
  /** Why the host certificate the server presented was not accepted, if
   * it presented one: the question is then about the key inside it. */
  certificate: string | null;
  /** The host was at another address when its stored profile last logged
   * in on this computer (#93): "r1 was 10.0.0.1 and is now 203.0.113.9". */
  moved?: string | null;
  /** The host is trusted only through certificate authorities, and the
   * device presented a plain key, or a certificate none of them vouches
   * for (the system ssh tab, #129). */
  unvouched?: boolean;
  /** Why the key cannot be remembered for this host name, if it cannot:
   * only "Trust once" is offered (#129). */
  cannotRemember?: string | null;
  /** The question is about a telnet session's TLS certificate (#133), not
   * an SSH host key: why no trusted authority vouches for it. The key is
   * then the certificate and its SHA-256 fingerprint. */
  tls?: string | null;
  /** The question is about the CA file a workspace names for telnet over
   * TLS (#133), before it is used: its path and the authorities in it. The
   * key is then the file and the SHA-256 of its contents; "trustAndRemember"
   * approves it with these contents. */
  caFile?: CaFileQuestion | null;
  /** The question is about the proxy command a host's settings name
   * (#127), before it runs: the program and its arguments. The key is then
   * the program; "trustOnce" runs it for this tab, "trustAndRemember"
   * approves it on this computer, "cancel" runs nothing for this tab. */
  proxyCommand?: ProxyCommandQuestion | null;
  /** The question is about the anti-idle text a host's settings name
   * (#340), before a session first types it. The key is then the text and
   * its SHA-256; "trustAndRemember" approves it on this computer,
   * "trustOnce" sends it in this tab, "cancel" connects without it. */
  antiIdle?: AntiIdleQuestion | null;
}

/** A host's break sequence, as the user is asked about it before Send
 * break first types it (#136). */
export interface BreakQuestion {
  /** What a yes names. */
  digest: string;
  /** The sequence, control characters written out. */
  shown: string;
  bytes: number;
  production: boolean;
  /** Why it cannot be approved for good, if it cannot. */
  cannotRemember: string | null;
}

/** The user's yes to a {@link BreakQuestion}: for the tab, or `always` on
 * this computer. */
export interface BreakApproval {
  digest: string;
  always: boolean;
}

/** An anti-idle text, as the user is asked about it before it is typed. */
export interface AntiIdleQuestion {
  /** The text, control characters written out (`\r`, `\n`, ...). */
  shown: string;
  /** Its length in bytes. */
  bytes: number;
  /** How often it would be typed, in seconds. */
  everySecs: number;
  /** The host is production. */
  production: boolean;
}

/** A proxy command, as the user is asked about it before it first runs. */
export interface ProxyCommandQuestion {
  /** The setting as written. */
  command: string;
  /** The program that would run: its full path. */
  program: string;
  /** `SHA256:` and the hash of the program's bytes (an approval covers
   * them with the path). */
  sha256: string;
  /** Its arguments as written (what an approval covers). */
  args: string[];
  /** Its arguments as they would run now (`%h`, `%p`, `%r` replaced). */
  argv: string[];
}

/** A workspace's CA file for telnet over TLS, as the user is asked about it. */
export interface CaFileQuestion {
  path: string;
  authorities: { subject: string; fingerprint: string }[];
}

export type HostKeyDecision = "trustAndRemember" | "trustOnce" | "cancel";

/**
 * A workspace host whose settings ask to forward the SSH agent, and that the
 * user has not approved it for: nothing reaches the device until answered.
 */
export interface AgentForwardingQuestion {
  /** Which question this is: the answer names it (#350). */
  id: number;
  /** The host's name in the workspace. */
  name: string;
  /** The address and port connected to. */
  host: string;
  port: number;
  /** What the connection goes through: the proxy, then each jump host's
   * address and port. */
  through: string[];
}

/** The way to the host of a question about a forwarding, to stand after its
 * address: nothing if it is direct. */
export function throughText(through: string[]): string {
  return through.length > 0 ? `, through ${visible(through.join(", "))}` : "";
}

/**
 * The answer: connect without forwarding (the default, and what closing the
 * question means), forward for this tab until it is closed, or always
 * forward to this host at this address (kept on this computer).
 */
export type AgentForwardingDecision =
  "withoutForwarding" | "forwardThisSession" | "alwaysForward";

/** What a device's programs may do to this computer's X server (#687): what
 * an untrusted program may, or all that one of this computer may. */
export type X11Kind = "limited" | "full";

/**
 * A workspace host whose settings ask to show the windows of its programs on
 * this computer's screen: nothing reaches the device until answered, as with
 * `AgentForwardingQuestion`.
 */
export interface X11Question extends AgentForwardingQuestion {
  kind: X11Kind;
}

/** The answer, as `AgentForwardingDecision`. "Always" is for limited only:
 * for full the core takes it for this session. */
export type X11Decision = AgentForwardingDecision;

/**
 * A port forward of a workspace host that the user has not approved, asked
 * before it opens: a remote one (`R`, #126), where the device would listen
 * and reach a service on this computer's side, or a local or dynamic one
 * (`L`, `D`, #98), where this computer would listen and any program on it
 * could reach what the device reaches. Nothing listens and nothing reaches
 * the device until answered.
 */
export interface RemoteForwardQuestion {
  /** Which question this is: the answer names it, and `spec` (#350). */
  id: number;
  /** The host's name in the workspace. */
  name: string;
  /** The address and port connected to. */
  host: string;
  port: number;
  /** What the connection goes through: the proxy, then each jump host's
   * address and port. */
  through: string[];
  /** The forward's name in the workspace, and as written. */
  forward: string;
  spec: string;
  /** Which kind of forward it is. */
  kind: ForwardQuestionKind;
  /** Where it listens: the device for a remote forward (`*`: every
   * address; port 0: one it picks), this computer for the others (port 0:
   * a free one). */
  listenAddress: string;
  listenPort: number;
  /** Whether it listens on a loopback address only. */
  listenLoopback: boolean;
  /** What a connection reaches. Remote: the service the device reaches
   * through this computer, its host as written, the addresses it resolved
   * to (the only ones connected to), and its port. Local: the host and port
   * as the device reaches them (no addresses). Dynamic: empty and 0. */
  toHost: string;
  toAddresses: string[];
  toPort: number;
  /** Remote only: whether every one of those addresses is this computer. */
  toLoopback: boolean;
}

/** `remote`: the device listens (`R`); `local`: this computer listens and
 * reaches one host and port through the device (`L`); `dynamic`: this
 * computer listens as a SOCKS5 proxy through the device (`D`). */
export type ForwardQuestionKind = "local" | "dynamic" | "remote";

/**
 * The answer: connect without it (the default, and what closing the question
 * means), open it for this tab until it is closed, or always open it for this
 * host (kept on this computer).
 */
export type RemoteForwardDecision =
  "doNotOpen" | "openThisSession" | "alwaysOpen";

/** A new id for one paste: every line of it carries the id, so the core can
 * refuse the rest of a paste whose first line stopped a snippet's steps. */
export const newPasteId = (): number => Math.floor(Math.random() * 2 ** 47) + 1;

/** Where input came from, as the shell routes it (`InputOrigin` in the
 * core): a terminal's origins (`terminalInput`), and a group paste's line. */
export type SessionInputOrigin = InputOrigin | "group-paste";

export interface Session {
  /** The core's id for the session, for duplicating it. */
  readonly id: number;
  /** Whether its traffic is encrypted on the network (telnet's is not). */
  readonly encrypted: boolean;
  /** Whether it forwarded the SSH agent to the device when opened; each
   * connected state says it again (`agentForwarded`). */
  readonly agentForwarded: boolean;
  readonly transport: Transport;
  /**
   * Input in this session's terminal, with where it came from (#123):
   * typed, the shell sends it to every member of the multi-send group if
   * this session's tab is in it; a group paste's line only to this session
   * and only while its tab is a member; anything else to this session
   * only. Resolves once the shell has answered it (#353): a pasted line
   * once the connection took it (handed on), or at once when its paste is
   * stopped or the session is being closed (it is on its way). A typed key
   * answered "stopped" went nowhere: it stopped a paste still being sent
   * (#536). `run`: the keys it is sent with, if any.
   */
  input(
    data: Uint8Array,
    origin: SessionInputOrigin,
    paste?: number,
    token?: string,
    run?: KeyRun,
  ): Promise<LineAnswer>;
  /** Input for this session alone (the terminal's replies, mouse reports). */
  write(data: Uint8Array): void;
  /** Sends a break after the input before it: the session's own (serial,
   * telnet), or its host's break sequence, typed (#136). Resolves to the
   * question to ask first when the user has not approved that sequence:
   * nothing was sent, and it is called again with their `approval`.
   * Rejects with why it could not be sent. */
  sendBreak(approval?: BreakApproval): Promise<BreakQuestion | null>;
  /** Answers the login prompt `question` (its `id`), one answer per
   * question; dropped if another question waits by then. */
  answer(question: number, answers: string[]): void;
  /** Decides the host-key question `question` (its `id`); dropped if
   * another question waits by then. */
  decideHostKey(question: number, decision: HostKeyDecision): void;
  /** Answers `onAgentForwarding`'s question `question` (its `id`);
   * dropped if another question waits by then (#350). */
  decideAgentForwarding(
    question: number,
    decision: AgentForwardingDecision,
  ): void;
  /** The same for `onX11Forwarding`'s question. */
  decideX11Forwarding(question: number, decision: X11Decision): void;
  /** Answers `onRemoteForward`'s question as it was shown (its `id` and
   * `spec`); dropped if another question waits by then (#350). */
  decideRemoteForward(
    question: Pick<RemoteForwardQuestion, "id" | "spec">,
    decision: RemoteForwardDecision,
  ): void;
  /** Answers the backup on login's question (`asking`) by its `id`; dropped
   * if another question waits by then. */
  decideLoginBackup(question: number, decision: LoginBackupDecision): void;
  resize(size: TerminalSize): void;
  /**
   * Closes the session once the input queued before it has gone. A paste
   * to a device that takes input slowly, or not at all, does not hold it
   * back (#98): its line waiting is answered as not sent.
   */
  close(): Promise<void>;
  /**
   * Opens the session again once it has closed. A session to a workspace
   * host connects as the host's settings and credential profile are now
   * (#130); a quick connection as it was made. Its events go to the same
   * handlers, starting with `connecting`. Resolves to a note for the
   * terminal when it logs in otherwise than before (null: none), and what
   * the app keeps of the session from then on, as its host is now (null:
   * unchanged); rejects with a `ReconnectFailure` when the host is gone or can no longer be
   * reached that way, or the session is still open.
   */
  /** `automatic`: the automatic reconnect, which follows no change of
   * the host's address (#93). `confirmed`: the address changes the user
   * just said yes to (a `ReconnectFailure`'s `confirm`). */
  reconnect(
    size: TerminalSize,
    automatic?: boolean,
    confirmed?: AddressChange[],
  ): Promise<{ note: string | null; record: SessionRecord | null }>;
  /** Forgets the session (closing it if open), when its terminal goes. */
  discard(): void;
  /**
   * This window gives the session up, to move it to another (#84).
   * Resolves once every byte this window was given has reached `onOutput`;
   * nothing more arrives here after.
   */
  release(): Promise<void>;
  /** Takes the session back after a release, when the move failed. */
  reattach(): Promise<void>;
  /**
   * Resolves once the input this window queued for the session has been
   * answered (#220): a session is not given up before it is sent.
   */
  drained(): Promise<void>;
  /** What the app keeps of the session, as any window shows it. A
   * reconnect may bring another. */
  record: SessionRecord;
  /**
   * For a session taken over from another window: what it had reported
   * to the windows before (#86). Null for a session opened here.
   */
  readonly taken: Reported | null;
}

/**
 * What a session reported to the windows shown it before this one (#86):
 * reported once, as events, so a window taking it over starts from these.
 * The events that waited for it are newer.
 */
export interface Reported {
  /** Where it stood (null: nothing shown yet). */
  state: SessionState | null;
  algorithms: NegotiatedAlgorithms[] | null;
  /** Why its log could not be written. */
  logFailure: string | null;
  backup: LoginBackupOutcome | null;
  /** The login questions it answered from the credential profile (#131). */
  loginAnswered: LoginAnswered | null;
  /** The shared connections to jump hosts it goes over (#125). */
  sharedJumps?: SharedJumpUse[];
}

/**
 * A telnet or serial session answered its device's login questions from
 * the host's credential profile (#131): which ones, never the secret.
 */
export interface LoginAnswered {
  /** The profile the answers came from. */
  profile: string;
  username: boolean;
  password: boolean;
  /** The enable password question was answered with the profile's enable
   * secret, after the privilege command the session sent. */
  enable: boolean;
}

/** Calls `handler` each time the session `id` answers a login question
 * of its device from the credential profile (#131). */
export function followLoginAnswers(
  id: number,
  handler: (answered: LoginAnswered) => void,
): Promise<UnlistenFn> {
  return listen<{ id: number; answered: LoginAnswered }>(
    "session-login-answered",
    (event) => {
      if (event.payload.id === id) handler(event.payload.answered);
    },
  );
}

/**
 * What the app keeps of each session (#84), whichever window shows it:
 * its name, host and header facts and its paste safety, as they were when
 * it opened.
 */
export interface SessionRecord {
  name: string;
  title: string;
  address: string | null;
  jumpHost: string | null;
  /** The proxy its first hop goes through (#127), as its setting writes
   * it; null: none. */
  proxy?: string | null;
  host: string | null;
  workspace: WorkspaceRoot | null;
  safety: PasteSafety;
  role: Role | null;
  /** Why the session is not safe, when it is the system's ssh client with
   * outdated algorithms rather than an SSH session of the app; null
   * otherwise. */
  insecure: string | null;
  /** The host's `local_echo` is on for a telnet or raw session (#357): the
   * session itself shows what is typed. */
  localEcho?: boolean;
  /** What Send break types in an SSH or raw TCP session, control characters
   * written out: its host's break sequence (#136). */
  breakSequence?: string;
}

/** Why a reconnect did not start (`Session.reconnect` rejects with it):
 * the reason and what to do about it. */
export interface ReconnectFailure {
  reason: string;
  advice: string | null;
  /** A stored password would go to a new address (#93): asked first. */
  confirm?: AddressChanges | null;
  /** The login is stored and the vault is locked (#96): the master
   * password is asked first. */
  locked?: boolean;
}

/** A reconnect's failure as the closed state shows it. */
export function reconnectFailure(error: unknown): {
  reason: string;
  advice: string | null;
  confirm: AddressChanges | null;
  locked: boolean;
} {
  if (typeof error === "object" && error !== null && "reason" in error) {
    const failure = error as ReconnectFailure;
    return {
      reason: String(failure.reason),
      advice: failure.advice ?? null,
      confirm: failure.confirm ?? null,
      locked: failure.locked ?? false,
    };
  }
  return { reason: String(error), advice: null, confirm: null, locked: false };
}

/** What the interface does with a session's events. */
export interface SessionHandlers {
  /**
   * Must call `consumed` once the bytes have been processed (for xterm.js,
   * from the write callback): flow control in the core stops reading from
   * the device while too much output is unconsumed.
   */
  onOutput: (bytes: Uint8Array, consumed: () => void) => void;
  onState: (state: SessionState) => void;
  /**
   * The server's login questions; answer them with `Session.answer`, or
   * close the session to refuse.
   */
  onPrompt: (prompt: LoginPrompt) => void;
  /**
   * A host key to decide on (`Session.decideHostKey`); the connection
   * waits for the decision.
   */
  onHostKey: (question: HostKeyQuestion) => void;
  /**
   * Whether to forward the SSH agent (`Session.decideAgentForwarding`),
   * asked before connecting; nothing reaches the device meanwhile.
   */
  onAgentForwarding: (question: AgentForwardingQuestion) => void;
  /** The same for X11 (`Session.decideX11Forwarding`, #687). */
  onX11Forwarding: (question: X11Question) => void;
  /**
   * Whether to open a remote forward (`Session.decideRemoteForward`), asked
   * before connecting, once per forward; nothing reaches the device
   * meanwhile.
   */
  onRemoteForward: (question: RemoteForwardQuestion) => void;
  /**
   * What each connection agreed on (jump hosts first), just before the
   * session is connected.
   */
  onAlgorithms: (algorithms: NegotiatedAlgorithms[]) => void;
  /**
   * The session's log could not be written (why, as a sentence); the
   * session goes on without it.
   */
  onLogFailure: (reason: string) => void;
  /**
   * How the host's backup on login ended (each connection, when the
   * host's `backup_on_login` setting is on); the terminal never waits
   * for it.
   */
  onBackup: (outcome: LoginBackupOutcome) => void;
}

/**
 * Where a backup on login stands, and how it ended. `asking`: not approved
 * yet, nothing is sent until `Session.decideLoginBackup` answers (#89);
 * `declined`: not this time; `started`: running out of sight.
 */
export type LoginBackupOutcome =
  | { kind: "asking"; question: LoginBackupQuestion }
  | { kind: "declined" }
  /** "Always" could not be kept on this computer: it runs this once. */
  | { kind: "notKept"; reason: string }
  | { kind: "started" }
  | { kind: "saved"; version: string; shrunk?: Shrunk }
  | { kind: "unchanged"; version: string }
  | { kind: "failed"; reason: string }
  /** After saved or unchanged: what writing it to the git store did (#163). */
  | { kind: "gitStore"; outcome: GitOutcome };

/** What a backup on login asks before it first runs for a host (#89). */
export interface LoginBackupQuestion {
  id: number;
  /** The host's name. */
  name: string;
  /** The lines it sends, in order. */
  commands: string[];
  /** The profile whose enable secret is typed at the privilege prompt. */
  enableSecretOf: string | null;
  platform: PlatformInUse;
  /** False: the definition comes from the workspace and is not approved. */
  platformApproved: boolean;
}

/** The answer to a `LoginBackupQuestion`. */
export type LoginBackupDecision = "notNow" | "always";

/** Where a new session comes from. */
export type SessionSource =
  /** `name` and `title`: what its tab and header show (its record's). */
  | {
      kind: "target";
      target: ConnectTarget;
      name: string;
      title: string;
      /** A restored layout's tab (#104): a jump host's login that was just
       * refused for another of them is not tried again (#125). */
      restored?: boolean;
      /** One of many tabs the user opened in one go, and when that was
       * (`Date.now()`): one of them finds out whether a stored
       * password is right before the others send it (#488). */
      together?: number;
    }
  /** A second connection like the open session with this id. */
  | { kind: "duplicate"; of: number }
  /**
   * The open session `id`, moved here from another window (#84):
   * `snapshot` is its terminal as that window showed it, written before
   * its output from then on; null when that window died and it is lost.
   */
  | { kind: "adopt"; id: number; snapshot: string | null };

/** A key was pressed in the closed session: no more automatic tries. */
export function stopAutoReconnect(id: number) {
  return invoke<void>("session_auto_reconnect_stop", { id });
}

/** The user reconnects by hand: the automatic tries start afresh. */
export function restartAutoReconnect(id: number) {
  return invoke<void>("session_auto_reconnect_restart", { id });
}

export function appName(): Promise<string> {
  return invoke<string>("app_name");
}

/**
 * The channels a session's events arrive on, and how to acknowledge its
 * output. Output can be consumed before the session id and this window's
 * consumer key are known; it is acknowledged once `ready` gives them. The
 * key ties acknowledgements to these channels: once the session has new
 * ones (a reconnect), the shell ignores acknowledgements for the old.
 */
function channels(handlers: SessionHandlers) {
  let known: { id: number; consumer: number } | null = null;
  let consumedEarly = 0;
  /** Output received on these channels (bytes), from `offset` on. */
  let received = 0;
  let offset = 0;
  let waiting: { upTo: number; resolve: () => void }[] = [];
  const acknowledge = (bytes: number) => {
    if (known === null) consumedEarly += bytes;
    else
      send(known.id, "session_acknowledge", {
        consumer: known.consumer,
        bytes,
      });
  };
  return {
    // Output travels on its own channel as raw bytes, not as JSON.
    onOutput: new Channel<ArrayBuffer>((buffer) => {
      received += buffer.byteLength;
      handlers.onOutput(new Uint8Array(buffer), () =>
        acknowledge(buffer.byteLength),
      );
      const reached = offset + received;
      for (const wait of waiting.filter((each) => reached >= each.upTo))
        wait.resolve();
      waiting = waiting.filter((each) => reached < each.upTo);
    }),
    onState: new Channel<SessionState>(handlers.onState),
    onPrompt: new Channel<LoginPrompt>(handlers.onPrompt),
    onHostKey: new Channel<HostKeyQuestion>(handlers.onHostKey),
    onAgentForwarding: new Channel<AgentForwardingQuestion>(
      handlers.onAgentForwarding,
    ),
    onX11Forwarding: new Channel<X11Question>(handlers.onX11Forwarding),
    onRemoteForward: new Channel<RemoteForwardQuestion>(
      handlers.onRemoteForward,
    ),
    onAlgorithms: new Channel<NegotiatedAlgorithms[]>(handlers.onAlgorithms),
    onLogFailure: new Channel<string>(handlers.onLogFailure),
    onBackup: new Channel<LoginBackupOutcome>(handlers.onBackup),
    /** `startsAt`: the output (bytes) other windows were given first. */
    ready(id: number, consumer: number, startsAt = 0) {
      known = { id, consumer };
      offset = startsAt;
      if (consumedEarly > 0) acknowledge(consumedEarly);
      consumedEarly = 0;
    },
    /** This window's key, once known. */
    key: () => known?.consumer ?? null,
    /**
     * Resolves once the output up to `upTo` (bytes since the relay
     * started) has reached `onOutput`. Channel messages can arrive after
     * a command's answer, so a release waits on this.
     */
    receivedUpTo(upTo: number): Promise<void> {
      if (offset + received >= upTo) return Promise.resolve();
      return new Promise((resolve) => waiting.push({ upTo, resolve }));
    },
  };
}

/** The channels alone, as a command takes them. */
function eventsOf(current: ReturnType<typeof channels>) {
  const { onOutput, onState, onPrompt, onHostKey, onAlgorithms } = current;
  const { onAgentForwarding, onX11Forwarding, onRemoteForward } = current;
  const { onLogFailure, onBackup } = current;
  return {
    onOutput,
    onState,
    onPrompt,
    onHostKey,
    onAgentForwarding,
    onX11Forwarding,
    onRemoteForward,
    onAlgorithms,
    onLogFailure,
    onBackup,
  };
}

/** A session taken over from another window, as the shell returns it. */
interface Attached extends Reported {
  consumer: number;
  offset: number;
  encrypted: boolean;
  agentForwarded: boolean;
  transport: Transport;
}

/** Shows the session `id` here: see `SessionSource`'s `adopt`. */
async function attach(id: number, handlers: SessionHandlers) {
  const current = channels(handlers);
  const attached = await invoke<Attached>("session_attach", {
    id,
    ...eventsOf(current),
  });
  current.ready(id, attached.consumer, attached.offset);
  return { current, attached };
}

/**
 * Calls a command on the session `id`. A call can lose a race with the
 * session closing; the closed state has already told the interface, so
 * that failure is not reported again.
 */
function send(id: number, command: string, args: Record<string, unknown>) {
  invoke(command, { id, ...args }).catch(() => {});
}

/** The last call of each session's input still in flight (#220). */
const writing = new Map<number, Promise<void>>();

/**
 * Counts each session's connections as this window knows them (a
 * reconnect starts a new one). Input queued for an older one is dropped,
 * never sent to the new (#220).
 */
const connections = new Map<number, number>();

/** Pasted lines dropped for a connection that ended, by session id. */
const droppedPasted = new Map<number, number>();

const isPasted = (args: Record<string, unknown>) =>
  args.origin === "pasted" || args.origin === "group-paste";

/**
 * How a line of input went, as the shell answers it (#353): sent; not
 * sent because its paste was stopped or the session is being closed (a
 * typed key: it stopped a paste still being sent, #536); or refused by the
 * core, and why.
 */
export type LineAnswer =
  { kind: "sent" } | { kind: "stopped" } | { kind: "refused"; reason: string };

/** Keys sent together (typed while a paste was on its way, #376): once
 * one of them stopped a paste, the ones after it are not sent (#536). */
export interface KeyRun {
  stopped: boolean;
}

const SENT: LineAnswer = { kind: "sent" };

/** The shell's answer as a `LineAnswer` (anything else: it was sent). */
function lineAnswer(answer: unknown): LineAnswer {
  const kind = (answer as { kind?: unknown } | null)?.kind;
  if (kind === "stopped") return { kind };
  if (kind === "refused")
    return { kind, reason: String((answer as { reason?: unknown }).reason) };
  return SENT;
}

/**
 * Sends input to the session `id` (`session_input`, `session_write`) one
 * call at a time: the next goes only when the shell has answered the one
 * before. A call per key, each its own request to the shell, can be handled
 * out of the order they were made in, and on a device that is `l0i0n0es`
 * for `lines`. The calls of one session keep the order they were made in,
 * whatever their origin, so the multi-send group's members too get a typed
 * line in order. Resolves to how the shell answered it (#353): a typed key
 * is answered "stopped" when it stopped a paste (#536). Once one of `run`
 * was, those of it still queued are not sent either.
 */
function sendInOrder(
  id: number,
  command: string,
  args: Record<string, unknown>,
  run?: KeyRun,
): Promise<LineAnswer> {
  const connection = connections.get(id) ?? 0;
  const pasted = isPasted(args);
  const start = (): Promise<LineAnswer> => {
    // Queued for a connection that has ended: never sent to the next.
    if ((connections.get(id) ?? 0) !== connection) return dropped();
    if (run?.stopped) return Promise.resolve({ kind: "stopped" });
    return invoke<unknown>(command, { id, ...args }).then((answer) => {
      const went = lineAnswer(answer);
      if (run && went.kind === "stopped") run.stopped = true;
      return went;
    });
  };
  const dropped = (): Promise<LineAnswer> => {
    if (pasted) droppedPasted.set(id, (droppedPasted.get(id) ?? 0) + 1);
    return Promise.resolve({
      kind: "refused",
      reason: "the connection it was for ended",
    });
  };
  // Nothing in flight: the call goes at once.
  const previous = writing.get(id);
  const answered = previous ? previous.then(start) : start();
  // A call that failed did not send its input.
  const result = answered.catch((error: unknown): LineAnswer => ({
    kind: "refused",
    reason: String(error),
  }));
  const call = result
    .then(() => {})
    .finally(() => {
      if (writing.get(id) === call) writing.delete(id);
    });
  writing.set(id, call);
  return result;
}

/**
 * Closes or discards the session `id` (`command`) from this window, once
 * the input queued before it has been sent (#220). A paste must not hold
 * it back (#98): the shell holds a pasted line until the device has room
 * for it, so it is told at once (`session_paste_stop`, not queued) that
 * the session is being closed. From then on it sends a pasted line only
 * if there is room for it, and answers the others as not sent, so the
 * queue drains at once; the paste that sent it then says how far it got.
 * The close goes only once the stop is answered: two requests can be
 * handled out of order, and a stop handled after the close would outlive
 * it, refusing every pasted line once the session reconnects.
 */
function stopSession(id: number, command: string): Promise<void> {
  const told = invoke("session_paste_stop", { id }).catch(() => {});
  const stop = () => send(id, command, {});
  return Promise.all([told, writing.get(id)]).then(stop);
}

/** What a session goes by is saved: its host, and the preferences (where it
 * is logged, #494). */
async function savedFirst() {
  await Promise.all([hostSavesDone(), preferencesSaved()]);
}

/**
 * Whether a session to `target` is logged to a file named with a
 * `{ticket}` (#151): the window asks for one before it opens the session.
 */
export async function logTicketNeeded(target: ConnectTarget): Promise<boolean> {
  await savedFirst();
  return invoke<boolean>("log_ticket_needed", { target });
}

/** A session just opened, as the shell returns it. */
interface Opened {
  id: number;
  /** The key this window's acknowledgements name. */
  consumer: number;
  encrypted: boolean;
  agentForwarded: boolean;
  transport: Transport;
  record: SessionRecord;
}

/**
 * Opens a session, to a target or as a copy of another session, for the
 * layout's tab `tab` (so the shell knows where its input goes).
 */
export async function openSession(
  source: SessionSource,
  tab: TabId,
  size: TerminalSize,
  handlers: SessionHandlers,
  /** What the user answered when asked for the log file name's ticket
   * (#151); null: not asked, or no ticket. */
  ticket: string | null = null,
): Promise<Session> {
  let current: ReturnType<typeof channels>;
  let id: number;
  let encrypted: boolean;
  let agentForwarded: boolean;
  let transport: Transport;
  let record: SessionRecord;
  let taken: Reported | null = null;
  await sessionJumpsFollowed();
  if (source.kind === "adopt") {
    const attached = await attach(source.id, handlers);
    current = attached.current;
    ({ encrypted, agentForwarded, transport } = attached.attached);
    id = source.id;
    const { state, algorithms, logFailure, backup, loginAnswered } =
      attached.attached;
    adoptSessionJumps(id, attached.attached.sharedJumps ?? []);
    taken = {
      state,
      algorithms,
      logFailure,
      backup,
      loginAnswered: loginAnswered ?? null,
    };
    record = (await sessionRecord(id)) ?? NO_RECORD;
  } else {
    await savedFirst();
    current = channels(handlers);
    const opened =
      source.kind === "target"
        ? await invoke<Opened>("session_open", {
            target: source.target,
            tab,
            name: source.name,
            title: source.title,
            size,
            ticket,
            restored: source.restored ?? false,
            together: source.together ?? null,
            ...eventsOf(current),
          })
        : await invoke<Opened>("session_duplicate", {
            id: source.of,
            tab,
            size,
            ...eventsOf(current),
          });
    ({ id, encrypted, agentForwarded, transport, record } = opened);
    current.ready(id, opened.consumer);
  }

  return {
    id,
    encrypted,
    agentForwarded,
    transport,
    record,
    taken,
    async release() {
      const upTo = await invoke<number>("session_release", {
        id,
        consumer: current.key(),
      });
      await current.receivedUpTo(upTo);
    },
    async reattach() {
      current = (await attach(id, handlers)).current;
    },
    async drained() {
      // More may be queued while waiting: until there is none.
      for (let queued = writing.get(id); queued; queued = writing.get(id))
        await queued;
    },
    input: (data, origin, paste, token, run) =>
      sendInOrder(
        id,
        "session_input",
        {
          data: Array.from(data),
          origin,
          paste: paste ?? null,
          // A pasted line's plan token (#116): without one the core sends
          // no pasted line.
          token: token ?? null,
        },
        run,
      ),
    write: (data) =>
      sendInOrder(id, "session_write", { data: Array.from(data) }),
    async sendBreak(approval) {
      for (let queued = writing.get(id); queued; queued = writing.get(id))
        await queued;
      return invoke<BreakQuestion | null>("session_break", {
        id,
        approval: approval ?? null,
      });
    },
    answer: (question, answers) =>
      send(id, "session_answer", { question, answers }),
    decideHostKey: (question, decision) =>
      send(id, "session_decide_host_key", { question, decision }),
    decideAgentForwarding: (question, decision) =>
      send(id, "session_decide_agent_forwarding", { question, decision }),
    decideX11Forwarding: (question, decision) =>
      send(id, "session_decide_x11_forwarding", { question, decision }),
    decideRemoteForward: (question, decision) =>
      send(id, "session_decide_remote_forward", {
        question: question.id,
        spec: question.spec,
        decision,
      }),
    decideLoginBackup: (question, decision) =>
      send(id, "session_decide_login_backup", { question, decision }),
    resize: (size) => send(id, "session_resize", { size }),
    close: () => stopSession(id, "session_close"),
    async reconnect(size, automatic = false, confirmed = []) {
      // What waits for the old connection is dropped; what is on its way
      // has been answered before the new one starts (#220).
      connections.set(id, (connections.get(id) ?? 0) + 1);
      await writing.get(id);
      // The one that comes by itself waits for no save: one may wait for the
      // user, who may be away.
      if (!automatic) await savedFirst();
      const lost = droppedPasted.get(id) ?? 0;
      droppedPasted.delete(id);
      // New channels: the old ones ended with the old connection.
      current = channels(handlers);
      const reconnected = await invoke<{
        consumer: number;
        note: string | null;
        record: SessionRecord | null;
      }>("session_reconnect", {
        id,
        size,
        automatic,
        confirmed,
        ...eventsOf(current),
      });
      current.ready(id, reconnected.consumer);
      // Queued lines of a paste are not sent to the new connection: said.
      const lostNote =
        lost > 0
          ? `${lost} pasted ${lost === 1 ? "line was" : "lines were"} not sent: the connection they were for ended.`
          : null;
      return {
        note: [lostNote, reconnected.note].filter(Boolean).join(" ") || null,
        record: reconnected.record,
      };
    },
    discard: () => {
      void stopSession(id, "session_discard");
    },
  };
}

/** Forgets the session `id` (closing it if open): a terminal that was to
 * show it went without it. */
export function discardSession(id: number) {
  send(id, "session_discard", {});
}

/** What the app keeps of the session `id`; null: none (discarded). */
export function sessionRecord(id: number): Promise<SessionRecord | null> {
  return invoke<SessionRecord | null>("session_record", { id });
}

/** A session the app keeps no record of (it should not happen). */
const NO_RECORD: SessionRecord = {
  name: "",
  title: "",
  address: null,
  jumpHost: null,
  host: null,
  workspace: null,
  safety: {
    environment: null,
    lineDelayMs: 0,
    waitPromptSecs: 0,
    encoding: "utf-8",
  },
  role: null,
  insecure: null,
};

/** The kind of X11 forwarding the session `id` has now, if any. */
export function x11Of(id: number): Promise<X11Kind | null> {
  return invoke("session_x11", { id });
}

/** Closes the windows of the session's programs, and shows no more of them
 * in this tab, reconnected or not. */
export function stopX11(id: number): Promise<void> {
  return invoke("session_x11_stop", { id });
}

/** Calls `changed` whenever a session starts or stops forwarding X11. */
export function onX11Changed(changed: () => void): Promise<UnlistenFn> {
  return listen("x11-changed", changed);
}
