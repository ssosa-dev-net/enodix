// The interface's view of the core's workspace: the tree it loaded, the
// files it could not load, and the edits it can make. Everything here is a
// call into the Tauri shell; the core writes the files and returns the
// reloaded workspace.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type { ListedCheck } from "./checks";
import type { JobStep, ListedSavedJob, SavedJob } from "./jobs";
import { keptComments, mayGo, type LostComments } from "./lostComments.svelte";
import { hostSavesDone } from "./hostSaves";
import type { WorkspaceRoot } from "./madeFor";

export interface CustomField {
  key: string;
  value: string;
}

export type Protocol = "ssh" | "telnet" | "raw" | "serial";
export type Environment = "production" | "staging" | "lab";

/** What the Backspace key sends (#100). */
export type BackspaceKey = "delete" | "control-h";
/** What the Delete key sends (#100). */
export type DeleteKey = "vt220" | "delete" | "control-h";
/** What Enter sends over telnet and raw TCP (#133). */
export type EnterSends = "crlf" | "cr";
/** Whether telnet and raw sessions echo typed input themselves (#133). */
export type LocalEcho = "auto" | "on" | "off";
/** What the device's programs may do to this computer's X server (#687). */
export type X11Forwarding = "off" | "limited" | "full";
/** The zone of the times in a session log's lines (#150). */
export type LogTimeZone = "local" | "offset" | "utc";
/** How a device's bytes stand for characters. */
export type Encoding = "utf-8" | "iso-8859-1" | "windows-1252" | "cp437";

/** The terminal type a session announces (`TERM`). */
export type TerminalType =
  "xterm-256color" | "xterm" | "vt100" | "ansi" | "linux";
export type Parity = "none" | "odd" | "even" | "mark" | "space";
export type FlowControl = "none" | "hardware" | "software";

/**
 * What applies to pastes into a host's sessions, and the environment that
 * colours them; see `enodix_core::paste`.
 */
export interface PasteSafety {
  environment: Environment | null;
  /** Milliseconds to wait between pasted lines. */
  lineDelayMs: number;
  /** Seconds a paste waits for the device's prompt after each line, at
   * most (0: it does not wait for it). */
  waitPromptSecs: number;
  /** How the device takes characters ("utf-8", "iso-8859-1", ...). */
  encoding: string;
}

/** The core's limits on the config history's retention settings. */
export const MAX_BACKUP_KEEP_VERSIONS = 100_000;
export const MAX_BACKUP_KEEP_DAYS = 36_500;

/** The core's limits on the session log's retention (days) and the size
 * (MiB) at which it starts a new file (#152). */
export const MAX_LOG_KEEP_DAYS = 36_500;
export const MAX_LOG_MAX_SIZE_MIB = 10_240;

/** The core's limits on `keepalive` and `anti_idle` (seconds), on
 * `keepalive_max`, and on the anti-idle string (bytes). */
export const MAX_INTERVAL_SECONDS = 86_400;
export const MAX_KEEPALIVE_MAX = 100;
export const MAX_ANTI_IDLE_SEND_BYTES = 256;
/** The core's limit on the break sequence (bytes). */
export const MAX_BREAK_SEQUENCE_BYTES = 32;

/** A number of seconds, or "off". */
export type Interval = number | "off";

/** The core's limit on `paste_line_delay`, in milliseconds. */
export const MAX_PASTE_LINE_DELAY_MS = 10_000;
/** The core's limit on `paste_wait_prompt`, in seconds. */
export const MAX_PASTE_WAIT_PROMPT_SECS = 3_600;

export interface WebLink {
  name: string;
  url: string;
}

export interface SerialSettings {
  /** The serial port to open, such as `COM3`. */
  port: string | null;
  baud_rate: number | null;
  data_bits: number | null;
  parity: Parity | null;
  stop_bits: number | null;
  flow_control: FlowControl | null;
}

/**
 * The connection settings a host or folder sets itself; null (or an empty
 * list) inherits from the folders above.
 */
export interface Settings {
  protocol: Protocol | null;
  port: number | null;
  credential_profile: string | null;
  /** The id of another host to connect through. */
  jump_host: string | null;
  legacy_crypto: boolean | null;
  /** Forward the SSH agent to the host (off unless set). */
  agent_forwarding: boolean | null;
  /** The windows of the device's programs, shown here (#687). */
  x11_forwarding: X11Forwarding | null;
  /** Telnet and serial sessions answer the device's login questions from
   * the credential profile (off unless set, #131). */
  answer_login: boolean | null;
  /** Telnet and serial sessions whose login was answered go on to enter
   * privileged mode with the profile's enable secret (off unless set,
   * #131). */
  enter_enable: boolean | null;
  /** Seconds opening a session may wait on the device. */
  connect_timeout: number | null;
  /** Seconds between SSH keepalives, or "off" (null: one per connect
   * timeout). */
  keepalive: Interval | null;
  /** Keepalives that may go unanswered before the session is lost. */
  keepalive_max: number | null;
  /** Seconds between anti-idle sends, or "off". */
  anti_idle: Interval | null;
  /** What anti-idle types into the device (null: nothing the device
   * shows). Never sent in the multi-send group. */
  anti_idle_send: string | null;
  /** What Send break types in an SSH or raw TCP session (null: such a
   * session has no break, #136). */
  break_sequence: string | null;
  logging: boolean | null;
  /** Whether an upload is checked on the device with its platform's
   * checksum command (#166); on unless set. */
  verify_uploads: boolean | null;
  /** Whether a session that drops tries again by itself. */
  auto_reconnect: boolean | null;
  /** Whether session logs write the time before each line. */
  log_timestamps: boolean | null;
  /** The zone of those times; local when null. */
  log_time_zone: LogTimeZone | null;
  /** Whether a session log starts with who, where and when and ends with when and why. */
  log_header: boolean | null;
  /** Whether a session log starts a new file at midnight; on when null. */
  log_rotate_daily: boolean | null;
  /** MiB at which a session log starts a new file (0: never; null: 100). */
  log_max_size: number | null;
  /** Days session logs are kept (0 or null: all). */
  log_keep_days: number | null;
  /** Whether the bytes as received are also logged, to a raw file. */
  log_raw: boolean | null;
  log_actions: boolean | null;
  /** Whether SSH sessions save the configuration once connected. */
  backup_on_login: boolean | null;
  /** Versions the config history keeps (0 or null: all). */
  backup_keep_versions: number | null;
  /** Days the config history keeps a version (0 or null: all). */
  backup_keep_days: number | null;
  environment: Environment | null;
  /** Milliseconds between pasted lines (0 to `MAX_PASTE_LINE_DELAY_MS`). */
  paste_line_delay: number | null;
  /** Seconds a paste waits for the device's prompt after each line (0 or
   * null: it does not). */
  paste_wait_prompt: number | null;
  terminal_type: TerminalType | null;
  encoding: Encoding | null;
  /** What the Backspace key sends. */
  backspace: BackspaceKey | null;
  /** What the Delete key sends. */
  delete_key: DeleteKey | null;
  /** What Enter sends over telnet and raw TCP. */
  enter_sends: EnterSends | null;
  /** Whether telnet and raw sessions echo typed input themselves. */
  local_echo: LocalEcho | null;
  /** Whether telnet runs over TLS (#133). */
  telnet_tls: boolean | null;
  /** The CA file telnet over TLS checks certificates against (#133). */
  tls_ca_file: string | null;
  /** The proxy the first hop goes through (#127): `socks5://host:port`,
   * `http://host:port`, or `off`. */
  proxy: string | null;
  /** The named secret holding the proxy's login (#127). */
  proxy_login: string | null;
  /** A program that carries the first hop over its input and output
   * (#127), with `%h`, `%p` and `%r`; never set with `proxy`. */
  proxy_command: string | null;
  /** The kind of device (`eos`, `srlinux`, ...); any text. */
  platform: string | null;
  web_links: WebLink[];
  /** Port forwards set here (#21): `L [address:]port:host:port`,
   * `D [address:]port`, or `off` to drop one set further up. */
  forwards: ForwardSetting[];
  /** Snippets pinned to the button bar here, by name (#107). */
  buttons: string[];
  serial: SerialSettings;
}

/** A named port forward, as written in a settings file. */
export interface ForwardSetting {
  name: string;
  forward: string;
}

/**
 * How an SSH session to a host is reached (#126): its address and port,
 * and a digest of the rest (its jump hosts, proxy, credential profile and
 * legacy crypto). One of the user's own forwards is kept for one, and
 * opens without asking only while the host is reached so.
 */
export interface OwnTarget {
  address: string;
  port: number;
  route: string;
}

/**
 * One of the user's own forwards of a host (#126): kept on this computer,
 * never in the workspace, and opened without asking while the host is
 * reached as it was kept for (`target`; `here` says whether it is now).
 */
export interface OwnForward {
  name: string;
  forward: string;
  target: OwnTarget;
  here: boolean;
}

/** The user's own forwards of a host, and how it is reached now (what
 * one added, or kept again, is kept for). */
export interface HostOwnForwards {
  now: OwnTarget;
  forwards: OwnForward[];
}

/** The user's own forwards of the open workspace's host `id`. */
export function ownForwards(
  workspace: WorkspaceRoot,
  id: string,
): Promise<HostOwnForwards> {
  return invoke<HostOwnForwards>("own_forwards_list", { workspace, id });
}

/** Adds `forward` to the user's own forwards of the host `id`, kept for
 * `shown`, how the host was shown reached (refused, with why, if it is not
 * so now or the core refuses the forward); the forwards as kept. */
export function addOwnForward(
  workspace: WorkspaceRoot,
  id: string,
  forward: ForwardSetting,
  shown: OwnTarget,
): Promise<HostOwnForwards> {
  return invoke<HostOwnForwards>("own_forward_add", {
    workspace,
    id,
    forward,
    shown,
  });
}

/** Changes the user's own forward `name` of the host `id` to `forward`,
 * kept for what it was kept for, `shown`; the forwards as kept. */
export function changeOwnForward(
  workspace: WorkspaceRoot,
  id: string,
  name: string,
  forward: string,
  shown: OwnTarget,
): Promise<HostOwnForwards> {
  return invoke<HostOwnForwards>("own_forward_change", {
    workspace,
    id,
    name,
    forward,
    shown,
  });
}

/** Removes the user's own forward `name` of the host `id`; the forwards
 * as kept. */
export function removeOwnForward(
  workspace: WorkspaceRoot,
  id: string,
  name: string,
): Promise<HostOwnForwards> {
  return invoke<HostOwnForwards>("own_forward_remove", { workspace, id, name });
}

/** Keeps the user's own forward `name` of the host `id` for how the host
 * is reached now, `shown` as the user saw it (refused if it is not so
 * now); the forwards as kept. */
export function keepOwnForwardHere(
  workspace: WorkspaceRoot,
  id: string,
  name: string,
  shown: OwnTarget,
): Promise<HostOwnForwards> {
  return invoke<HostOwnForwards>("own_forward_keep_here", {
    workspace,
    id,
    name,
    shown,
  });
}

/** Why the core would refuse the forward `forward` named `name`, in the
 * workspace or as the user's own (`own`: `off` is refused); null if it
 * would not. */
export async function forwardProblem(
  name: string,
  forward: string,
  own: boolean,
): Promise<string | null> {
  return (
    (await invoke<string | null>("forward_check", { name, forward, own })) ??
    null
  );
}

/** Where an effective setting comes from. */
export type Origin =
  { kind: "default" } | { kind: "host" } | { kind: "folder"; path: string };

export interface Effective<T> {
  value: T;
  origin: Origin;
}

/** What applies to a host or folder once inheritance is resolved. */
export interface EffectiveSettings {
  protocol: Effective<Protocol>;
  /** Null: the protocol's own default port. */
  port: Effective<number> | null;
  credential_profile: Effective<string> | null;
  jump_host: Effective<string> | null;
  /** Where the jump host that would apply is set, when it cannot be read
   * (#620): `jump_host` is then null, and nothing connects. */
  unusable_jump_host: Origin | null;
  legacy_crypto: Effective<boolean>;
  /** Off by default. */
  agent_forwarding: Effective<boolean>;
  x11_forwarding: Effective<X11Forwarding>;
  /** Off by default (#131). */
  answer_login: Effective<boolean>;
  /** Off by default (#131). */
  enter_enable: Effective<boolean>;
  /** In seconds. */
  connect_timeout: Effective<number>;
  /** Null: one per connect timeout. */
  keepalive: Effective<Interval> | null;
  /** 2 by default. */
  keepalive_max: Effective<number>;
  /** Off by default. */
  anti_idle: Effective<Interval>;
  anti_idle_send: Effective<string> | null;
  break_sequence: Effective<string> | null;
  logging: Effective<boolean>;
  /** On by default. */
  verify_uploads: Effective<boolean>;
  /** Off by default. */
  auto_reconnect: Effective<boolean>;
  /** Off by default. */
  log_timestamps: Effective<boolean>;
  /** Local time by default. */
  log_time_zone: Effective<LogTimeZone>;
  /** On by default. */
  log_header: Effective<boolean>;
  /** On by default. */
  log_rotate_daily: Effective<boolean>;
  /** In MiB; 100 by default, 0 for no limit. */
  log_max_size: Effective<number>;
  /** 0 (keep all) by default. */
  log_keep_days: Effective<number>;
  /** Off by default. */
  log_raw: Effective<boolean>;
  log_actions: Effective<boolean>;
  /** Off by default. */
  backup_on_login: Effective<boolean>;
  /** 0 (keep all) by default. */
  backup_keep_versions: Effective<number>;
  /** 0 (keep all) by default. */
  backup_keep_days: Effective<number>;
  environment: Effective<Environment> | null;
  /** In milliseconds; 0 by default. */
  paste_line_delay: Effective<number>;
  /** In seconds; 0 (do not wait for the prompt) by default. */
  paste_wait_prompt: Effective<number>;
  /** `xterm-256color` by default. */
  terminal_type: Effective<TerminalType>;
  /** `utf-8` by default. */
  encoding: Effective<Encoding>;
  /** `delete` (`0x7F`) by default. */
  backspace: Effective<BackspaceKey>;
  /** `vt220` (`ESC [ 3 ~`) by default. */
  delete_key: Effective<DeleteKey>;
  /** `crlf` by default. */
  enter_sends: Effective<EnterSends>;
  /** `auto` by default. */
  local_echo: Effective<LocalEcho>;
  /** Off by default. */
  telnet_tls: Effective<boolean>;
  /** `null`: the system's certificate authorities. */
  tls_ca_file: Effective<string> | null;
  /** `null`: connected directly, as `off` is. */
  proxy: Effective<string> | null;
  /** `null`: the proxy is sent no login. */
  proxy_login: Effective<string> | null;
  /** `null`: none, or a nearer `proxy` counts. */
  proxy_command: Effective<string> | null;
  /** Where the proxy (or proxy command) that would apply is set, when it
   * cannot be read (#620): both are then null, and nothing connects
   * unless a jump host is reached first. */
  unusable_proxy: Origin | null;
  platform: Effective<string> | null;
  web_links: Effective<WebLink>[];
  forwards: Effective<ForwardSetting>[];
  /** The pins that apply, nearest level first, each name once. */
  buttons: Effective<string>[];
  serial: {
    /** Null when nothing sets a port. */
    port: Effective<string> | null;
    baud_rate: Effective<number>;
    data_bits: Effective<number>;
    parity: Effective<Parity>;
    stop_bits: Effective<number>;
    flow_control: Effective<FlowControl>;
  };
  /** Every tag from the root down, with its nearest origin. */
  tags: Effective<string>[];
}

export interface Host {
  /** The host file's path in the workspace; identifies the host. */
  id: string;
  name: string;
  /** The management address. */
  address: string;
  vendor: string | null;
  model: string | null;
  serial_number: string | null;
  site: string | null;
  building: string | null;
  room: string | null;
  rack: string | null;
  rack_unit: string | null;
  /** The id of the host's role, as its file names it. */
  role: string | null;
  description: string | null;
  tags: string[];
  custom: CustomField[];
  /** The settings the host sets itself (its own platform among them). */
  settings: Settings;
}

/** The settings that can be written to many hosts, as the core reads them. */
export const SETTING_LABELS: [ImportSetting, string][] = [
  ["protocol", "Protocol"],
  ["port", "Port"],
  ["credential_profile", "Credential profile"],
  ["jump_host", "Jump host"],
  ["environment", "Environment"],
  ["legacy_crypto", "Legacy crypto"],
  ["terminal_type", "Terminal type"],
  ["logging", "Logging"],
  ["serial_port", "Serial port"],
  ["baud_rate", "Baud rate"],
  ["data_bits", "Data bits"],
  ["parity", "Parity"],
  ["stop_bits", "Stop bits"],
  ["flow_control", "Flow control"],
];

/** The optional built-in text fields of a host, in display order. */
export const HOST_TEXT_FIELDS = [
  ["vendor", "Vendor"],
  ["model", "Model"],
  ["serial_number", "Serial number"],
  ["site", "Site"],
  ["building", "Building"],
  ["room", "Room"],
  ["rack", "Rack"],
  ["rack_unit", "Rack unit"],
] as const satisfies readonly (readonly [keyof Host, string])[];

export interface Folder {
  name: string;
  /** Path relative to the workspace root; empty for the root. */
  path: string;
  description: string | null;
  /** Tags every host below carries too. */
  tags: string[];
  /** The settings the folder sets for everything below it. */
  settings: Settings;
  folders: Folder[];
  hosts: Host[];
}

/** The icons a role can have; see `RoleIcon.svelte`. */
export type RoleIcon =
  | "core"
  | "distribution"
  | "access"
  | "router"
  | "firewall"
  | "load_balancer"
  | "wireless_controller"
  | "access_point"
  | "console_server"
  | "server"
  | "switch"
  | "cloud"
  | "storage"
  | "generic"
  | "unknown";

/** A role a host can have: built in, the workspace's own, or undefined. */
export interface Role {
  id: string;
  name: string;
  icon: RoleIcon;
  /** `#rrggbb`. */
  color: string;
  source: "built_in" | "workspace" | "undefined";
}

export interface Problem {
  file: string;
  message: string;
}

/**
 * How a condition's values are compared: `glob` the whole value ignoring
 * case, `regex` found anywhere in it, `cidr` an address within a prefix,
 * `range` an address from one to another (the last two only for `address`).
 */
export type MatchKind = "glob" | "regex" | "cidr" | "range";

/**
 * A condition of a saved filter. `field` is a built-in host field (`name`,
 * `address`, `vendor`, ..., `role`), `tag`, `custom.<key>` or `text`;
 * `value`, or any of `alternatives`, matches the whole value ignoring case
 * (`kind` says otherwise), `*` standing for any text (for `text`: words
 * searched as the palette does). With `negate` it holds when none match.
 * The three optional fields are left out when they have their defaults.
 */
export interface Condition {
  field: string;
  value: string;
  alternatives?: string[];
  negate?: boolean;
  kind?: MatchKind;
}

/** A named view of the inventory: the hosts meeting every condition. */
export interface SavedFilter {
  name: string;
  conditions: Condition[];
}

/** What a saved filter shows: its hosts, and the folders holding them. */
export interface FilterView {
  hosts: string[];
  folders: string[];
}

/** A field of a host that a search matched. */
export interface FieldMatch {
  /** `name`, `address`, `tag`, a built-in field, `role` or `custom.<key>`. */
  field: string;
  value: string;
}

export interface SearchHit {
  id: string;
  name: string;
  address: string;
  matches: FieldMatch[];
}

export interface SearchResults {
  /** The best hits, best first. */
  hits: SearchHit[];
  /** How many hosts matched in all. */
  total: number;
}

/**
 * A highlight rule: text matching `pattern` (a regular expression of the
 * core's syntax; `(?i)` ignores case) shows in `color`.
 */
export interface HighlightRule {
  name: string;
  pattern: string;
  /** `#rrggbb`, or a terminal palette colour (`HIGHLIGHT_COLOR_NAMES`). */
  color: string;
  enabled: boolean;
}

/** The palette colours a rule can use; they follow the terminal's theme. */
export const HIGHLIGHT_COLOR_NAMES = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "bright-black",
  "bright-red",
  "bright-green",
  "bright-yellow",
  "bright-blue",
  "bright-magenta",
  "bright-cyan",
  "bright-white",
] as const;

/** A rule as the workspace lists it. */
export interface ListedRule {
  rule: HighlightRule;
  /** `changed`: a built-in rule the workspace changes. */
  source: "builtIn" | "changed" | "workspace";
  /** Why its pattern cannot be used; such a rule highlights nothing. */
  error: string | null;
}

/** A highlighted part of a line, in code points from its start. */
export interface HighlightSpan {
  start: number;
  /** Exclusive. */
  end: number;
  color: string;
  rule: string;
}

/**
 * How the app drives a kind of device. Patterns (`prompt`,
 * `privilege_prompt`, `ignored_lines`, `error_patterns`) are regular expressions of the
 * core's syntax; null values are not set.
 */
export interface PlatformDefinition {
  name: string;
  /** Other names a host's platform may give for it (e.g. `arista_eos`). */
  otherNames: string[];
  prompt: string;
  disablePaging: string | null;
  privilegeCommand: string | null;
  privilegePrompt: string | null;
  showConfig: string | null;
  ignoredLines: string | null;
  /**
   * A pattern for the output lines in which the device reports a refused
   * command: a snippet job stops a host at the first (#156), and a backup
   * that begins or ends with one keeps nothing (#512).
   */
  errorPatterns: string | null;
  /**
   * A pattern for the whole last line of a pager waiting for a key
   * (`--More--`): a job answers it with a space and keeps nothing of it
   * (#157).
   */
  pagerPattern: string | null;
  /** Seconds a host may stay quiet before a job fails it, if the job sets none (#157). */
  quietTimeout: string | null;
  /** Seconds one command may take, if the job sets none (#157). */
  commandTimeout: string | null;
  /**
   * The command that prints a file's checksum, with `{path}` where the
   * path goes: run on the device after an upload to check it (#166).
   */
  checksumCommand: string | null;
  /** Which checksum it prints: `md5` (the default) or `sha256`. */
  checksumAlgorithm: string | null;
  /** Where files belong on the device, as it writes the path (`flash:`). */
  fileFolder: string | null;
  /**
   * Commands the command guard asks about on top of those the app always
   * guards (#120): one per line or separated by commas, written as
   * `rel[oad]` (the part in brackets may be left out). Only adds.
   */
  guardedCommands: string | null;
  /** The whole last line of a telnet or serial login's username question,
   * answered from the credential profile when the host says so (#131). */
  usernamePrompt?: string | null;
  /** The same for the password question. */
  passwordPrompt?: string | null;
  /**
   * The command that logs out of the device (`exit`), sent at the end of a
   * job on a serial console (#134): closing the port does not log out.
   */
  logoutCommand?: string | null;
  /**
   * The command that lists a folder with the bytes free there, with
   * `{folder}` where it goes (`dir {folder}`): asked before a file is sent
   * to a device whose SFTP does not say (#686).
   */
  freeSpaceCommand?: string | null;
  /**
   * A pattern for secrets the built-in masking rules miss (#346): the text
   * of its first group, or the whole match, is masked on every line of a
   * configuration that leaves the app masked. Only adds.
   */
  secretPatterns?: string | null;
  /**
   * A pattern for the last line of a whole configuration (`^end$`): a
   * backup that ends otherwise keeps nothing (#512).
   */
  configEnd?: string | null;
  /** The least number of lines a configuration has: a backup with fewer
   * keeps nothing (#512). */
  configMinLines?: string | null;
}

/**
 * The platform definition that drives a host, where it comes from and its
 * digest (#89): what the user reads, and approves, before a definition
 * from the workspace is used for anything sent out of sight.
 */
export interface PlatformInUse {
  definition: PlatformDefinition;
  source: "builtIn" | "changed" | "workspace";
  digest: string;
  /** For a built-in definition the workspace changes: the built-in one. */
  builtIn?: PlatformDefinition;
}

/**
 * Approves on this computer the open workspace's platform definition
 * `name` as it was shown (`digest`); refused if it changed since.
 */
export function approvePlatform(
  workspace: WorkspaceRoot,
  name: string,
  digest: string,
) {
  return invoke<void>("platform_approve", { workspace, name, digest });
}

/** Which retention setting a workspace asks to delete by (#357). */
export type RetentionKind = "backupVersions" | "backupDays" | "logDays";

/**
 * A retention a host's settings ask for that is not approved on this
 * computer (#357): until it is, it deletes nothing.
 */
export interface RetentionAsk {
  kind: RetentionKind;
  /** The setting's key, such as `backup_keep_versions`. */
  setting: string;
  value: number;
  /** How many config versions or log files it would delete now. */
  wouldDelete: number;
  /** Approved, but deleting by age is held: the yes asked is to delete
   * `wouldDelete` versions now (`deleteHeldRetention`). */
  held: boolean;
  /** The question, in the user's words. */
  question: string;
}

/** The retentions the open workspace's host `host` asks for that are not
 * approved on this computer. */
export function retentionAsks(workspace: WorkspaceRoot, host: string) {
  return invoke<RetentionAsk[]>("retention_asks", { workspace, host });
}

/** Approves the open workspace's host `host` keeping `value` of `kind` on
 * this computer, as the user was asked (another host asks for itself). */
export function approveRetention(
  workspace: WorkspaceRoot,
  host: string,
  kind: RetentionKind,
  value: number,
) {
  return invoke<void>("retention_approve", { workspace, host, kind, value });
}

/** Deletes the `count` versions of `host` a held deleting by age of `days`
 * would delete, as the user was shown; refused if that changed. */
export function deleteHeldRetention(
  workspace: WorkspaceRoot,
  host: string,
  days: number,
  count: number,
) {
  return invoke<number>("retention_delete_held", {
    workspace,
    host,
    days,
    count,
  });
}

/** A platform definition as the workspace lists it. */
export interface ListedPlatform {
  definition: PlatformDefinition;
  /** `changed`: a built-in definition the workspace changes. */
  source: "builtIn" | "changed" | "workspace";
  /** Why a pattern cannot be used; such a definition is not used. */
  error: string | null;
  /** Built in, but written from the manuals: tried on no real device (#86). */
  unverified?: boolean;
}

/** What a chooser says about such a platform. */
export const UNVERIFIED = "not verified on a real device";

/**
 * A named piece of text to send to a session. Its text is a template:
 * `{{address}}`, `{{name}}`, `{{custom.<key>}}` and the host's other fields
 * are filled in; the user is asked for any other `{{variable}}`.
 */
export interface Snippet {
  name: string;
  /** What the panel lists it under; null: no group. */
  group: string | null;
  /** Empty when it has steps. */
  text: string;
  /** Its steps (#23), run on the open session in place of a text. */
  steps?: SnippetSteps;
}

/** What a step waits for after its line (or, with none, by itself). */
export type StepWait =
  { kind: "prompt" } | { kind: "for"; pattern: string } | { kind: "nothing" };

/** When a step runs (#162). */
export type StepCondition =
  { kind: "if"; pattern: string } | { kind: "unless"; pattern: string };

/** A snippet's steps, as the snippets file holds them (#23). */
export interface SnippetSteps {
  steps: {
    send: string | null;
    wait: StepWait;
    timeoutSecs: number | null;
    /** Run only if, or unless, the pattern showed in the last output
     * (#162); null or absent: always. */
    condition?: StepCondition | null;
    /** The values kept from the step's output, for `{{name}}` in the
     * lines of later steps (#162). */
    capture?: { name: string; pattern: string }[];
  }[];
  answers: { when: string; send: string }[];
  stops: string[];
  timeoutSecs: number;
}

/**
 * A snippet made ready to send: its lines, the variables to ask for, or
 * (one with steps, #23) ready for its steps to run on the session.
 */
export type Expansion =
  | { kind: "lines"; lines: string[] }
  | { kind: "missing"; names: string[] }
  | { kind: "steps" }
  /** It goes to a shell on this computer, for the first time: ask, then
   * `approveSnippetHere`, then expand again. */
  | { kind: "askHere"; question: LocalSnippetQuestion };

/** What is asked before a snippet first runs on this computer. */
export interface LocalSnippetQuestion {
  name: string;
  /** Its lines, hidden characters written out by the core. */
  lines: string[];
  /** What identifies it as shown. */
  digest: string;
}

export interface WorkspaceView {
  /** Higher is newer: a view older than the one shown is stale. */
  revision: number;
  /**
   * The folder it was opened from, which says which workspace it is: every
   * command that names something of a workspace (a host, a folder, a
   * profile, a secret, a kept run) takes the root of the one it was made
   * for as `workspace`, and is refused while another one is open (#518).
   * Read it where the form, the question or the tab is made
   * (`workspaceHere`), never as the command is called.
   */
  root: WorkspaceRoot;
  /** The workspace's identifier, the same wherever its folder is; null
   * while it could not be given one. */
  id: string | null;
  tree: Folder;
  /** The roles a host can be given. */
  roles: Role[];
  /** The role each host that has one shows (neutral if undefined), by id. */
  host_roles: Record<string, Role>;
  /** Every host's environment and paste line delay, by id. */
  host_safety: Record<string, PasteSafety>;
  /** The saved filters, in file order. */
  filters: SavedFilter[];
  /** The highlight rules: the workspace's own first, then the built-in. */
  highlight_rules: ListedRule[];
  /** The platform definitions: the built-in ones first. */
  platforms: ListedPlatform[];
  /**
   * Each usable definition's name and other names (trimmed, lower case)
   * with the name of the definition it finds.
   */
  platform_names: Record<string, { definition: string; usable: boolean }>;
  /** The snippets, in file order. */
  snippets: Snippet[];
  /** The saved jobs, in file order. */
  saved_jobs: ListedSavedJob[];
  /** The rules for the hosts' configurations (#710), in file order. */
  check_rules: ListedCheck[];
  problems: Problem[];
  /**
   * Why what is shown is not what the folder holds now: it cannot be
   * reached, or came back as another workspace. Edits are refused
   * meanwhile; null when the workspace is loaded from its folder.
   */
  unavailable: Unavailable | null;
}

/** Why the workspace shown is not what its folder holds now. */
export type Unavailable = (
  | { kind: "unreachable"; reason: string }
  | { kind: "otherWorkspace"; id: string | null }
) & {
  /** What it is, as one line. */
  message: string;
  /** What happens meanwhile and what to do. */
  explanation: string;
};

/** The workspace after an edit, and what the edit returned. */
export interface Edited<T> {
  workspace: WorkspaceView;
  result: T;
}

/** A host whose id changed: renamed or moved, or a folder above it was. */
export interface HostMove {
  from: string;
  to: string;
}

/** History that did not follow its host to the new path (#99). */
export interface LeftHistory {
  /** The host's new id, and its id before. */
  host: string;
  from: string;
  kind: "sessionLogs" | "configHistory";
  /** Where the history (or the part not moved) is. */
  folder: string;
  reason: string;
}

/**
 * The workspace after renaming or moving a host or folder: the new id or
 * path, the hosts that moved, the references to them that could not be
 * rewritten and the history that stayed behind.
 */
export interface Relocated<T> extends Edited<T> {
  moved: HostMove[];
  notRewritten: Problem[];
  left: LeftHistory[];
}

export type FolderDeleted =
  | { kind: "deleted"; workspace: WorkspaceView }
  /** Nothing was deleted; `holds` says what is in it ("12 files, 8 of them
   * hosts that could not be read"), as `contents` counts it. */
  | { kind: "needsConfirmation"; contents: FolderContents; holds: string };

/** What a folder holds, as the question before its delete said. */
export interface FolderContents {
  files: number;
  hosts: number;
  unreadHosts: number;
  /** Which files these are, for the core to compare. */
  seen: number;
}

/** Asks the user for a folder (titled `title`); null if they cancel. */
export async function pickWorkspaceFolder(
  title = "Open workspace folder",
): Promise<string | null> {
  const folder = await open({ directory: true, title });
  return typeof folder === "string" ? folder : null;
}

/**
 * What a folder holds, as the core tells (#131): host files or a
 * workspace's own files, nothing (hidden entries and empty folders), or
 * other things only, which opening would make a workspace.
 */
export type FolderKind = "workspace" | "empty" | "other";

/**
 * What the start found about where the app's data is (#128: config
 * backups, job results and the Python environment moving to the local
 * data folder) that the user should be told.
 */
export interface DataNotice {
  /** `data`: a data folder itself (a `notPrivate` notice, #356). */
  what: "configs" | "jobs" | "python" | "data";
  kind:
    | "notMoved"
    | "bothHold"
    | "otherCopyRunning"
    | "leftBehind"
    | "setUpAgain"
    | "notPrivate";
  message: string;
}

/** The start's notices about the data folders; empty when none. */
export function dataNotices(): Promise<DataNotice[]> {
  return invoke<DataNotice[]>("data_notices");
}

/** What the start's one-time clean-up of kept job runs did (#94). */
export interface CleanedRuns {
  runs: number;
  answers: number;
  failed: string[];
  /** Reasons left as they were: they may quote a short answer. */
  left: string[];
}

/**
 * What the one-time clean-up of kept runs removed (the answers to
 * secret-looking variables), told once; null when there is nothing to tell.
 */
export function runsCleaned(): Promise<CleanedRuns | null> {
  return invoke<CleanedRuns | null>("runs_cleaned");
}

/** What kind of folder `path` is; nothing is written. */
export function folderKind(path: string): Promise<FolderKind> {
  return invoke<FolderKind>("workspace_folder_kind", { path });
}

/**
 * Opens a workspace folder (an existing one is added to the known
 * workspaces); it reopens on the next launch. A folder of other things is
 * refused unless the user said yes to making it a workspace (`confirmed`).
 */
export function openWorkspace(
  path: string,
  confirmed = false,
): Promise<WorkspaceView> {
  return invoke<WorkspaceView>("workspace_open", { path, confirmed });
}

/**
 * Creates a new, empty workspace in `path` (a missing or empty folder) and
 * opens it.
 */
export function createWorkspace(path: string): Promise<WorkspaceView> {
  return invoke<WorkspaceView>("workspace_create", { path });
}

/** A workspace the app knows, as the switcher lists it. */
export interface KnownWorkspace {
  path: string;
  /** Its folder's name. */
  name: string;
  /** Whether it is the open workspace. */
  open: boolean;
  /** Whether its folder is there. */
  available: boolean;
}

/** The known workspaces, most recently opened first. */
export function listWorkspaces(): Promise<KnownWorkspace[]> {
  return invoke<KnownWorkspace[]>("workspaces_list");
}

/** Takes a workspace off the list (its folder is left alone). */
export function forgetWorkspace(path: string): Promise<KnownWorkspace[]> {
  return invoke<KnownWorkspace[]>("workspace_forget", { path });
}

/**
 * Calls `handler` with the open workspace each time files changed outside
 * the app (a git pull, an editor) and the core reloaded it.
 */
export function onWorkspaceChanged(
  handler: (workspace: WorkspaceView) => void,
): Promise<UnlistenFn> {
  return listen<WorkspaceView>("workspace-changed", (event) =>
    handler(event.payload),
  );
}

/** The workspace open now, if any (a session window's palette, #88). */
export function currentWorkspace(): Promise<WorkspaceView | null> {
  return invoke<WorkspaceView | null>("workspace_current");
}

/** Reopens the last opened workspace, if any. */
export function restoreWorkspace(): Promise<WorkspaceView | null> {
  return invoke<WorkspaceView | null>("workspace_restore");
}

/** One of a host's web links, filled and checked by the core. */
export interface HostWebLink {
  name: string;
  /** The URL as written, with its variables. */
  template: string;
  origin: Origin;
  /** What clicking it opens; `null` if it is refused. */
  url: string | null;
  /** Why it is refused (not an http/https URL, a field without a value). */
  refused: string | null;
}

/** What a button of the bar sends: the snippet it names (#107). */
export interface ButtonSnippet {
  /** The snippet's own name, as the workspace spells it. */
  name: string;
  /** The first line of its text (variables unfilled); empty with steps. */
  firstLine: string;
  /** The number of steps, for a snippet with steps. */
  steps: number | null;
}

/** One button of a host's bar, in the order it is shown. */
export interface HostButton {
  /** The name the pin gives. */
  pin: string;
  source:
    | { kind: "host" }
    | { kind: "folder"; path: string }
    | { kind: "platform"; name: string };
  /** Null when the workspace has no snippet of that name. */
  snippet: ButtonSnippet | null;
  /** Why it cannot be sent. */
  problem: string | null;
}

/** The bar's buttons for a session to the host `id` (null: no bar). */
export function snippetButtons(workspace: WorkspaceRoot, id: string | null) {
  return invoke<HostButton[]>("snippet_buttons", { workspace, host: id });
}

/** The bar's buttons for the session `id`, as a session window shows. */
export function sessionButtons(id: number) {
  return invoke<HostButton[]>("session_buttons", { id });
}

/** The web links that apply to the host `id`, merged down the tree. */
export function hostWebLinks(
  workspace: WorkspaceRoot,
  id: string,
): Promise<HostWebLink[]> {
  return invoke("host_web_links", { workspace, id });
}

/**
 * Opens the host `id`'s web link `name` in the default browser and returns
 * the URL; rejected with the reason unless it is an http or https URL.
 */
export async function openWebLink(
  workspace: WorkspaceRoot,
  id: string,
  name: string,
): Promise<string> {
  await hostSavesDone();
  return invoke("web_link_open", { workspace, id, name });
}

/**
 * Shows the folder of the host's session logs in the system's file manager
 * (created first if nothing was logged yet).
 */
export function openLogFolder(
  workspace: WorkspaceRoot,
  id: string,
): Promise<void> {
  return invoke("logs_open_folder", { workspace, id });
}

/** Whether both name the same entry, as the core tells: ignoring blanks
 * around them, case and Unicode form. */
export function sameName(a: string, b: string): boolean {
  const plain = (name: string) => name.trim().normalize("NFC").toLowerCase();
  return plain(a) === plain(b);
}

/** Why the core refused to save over or delete an entry of a workspace-wide
 * file, or a folder's description: it is not as it was shown here any more
 * (#521, #596). */
export class ChangedOnDisk {
  constructor(
    readonly why: string,
    /** The entry as the file has it; null: it is gone. */
    readonly now: unknown,
  ) {}

  toString() {
    return this.why;
  }
}

/**
 * Calls `command`, which edits the workspace. The core refuses one that
 * would remove comments from a file, and says which: the user is asked, and
 * the same edit is made once they may go, or fails with nothing saved (#533).
 * It fails too if the workspace changed meanwhile (a git pull) or another was
 * opened: the edit holds what the window showed before that. A save over an
 * entry that changed on disk, or its delete, fails with `ChangedOnDisk`.
 */
export async function editing<T>(
  command: string,
  args: { workspace: WorkspaceRoot } & Record<string, unknown>,
): Promise<T> {
  for (;;) {
    try {
      return await invoke<T>(command, args);
    } catch (refused) {
      const {
        losesComments: lost,
        askedAt,
        changedOnDisk,
      } = (refused ?? {}) as {
        losesComments?: LostComments[];
        askedAt?: { root: string; revision: number };
        changedOnDisk?: { why: string; now: unknown };
      };
      if (changedOnDisk)
        throw new ChangedOnDisk(changedOnDisk.why, changedOnDisk.now);
      if (!lost) throw refused;
      if (!(await mayGo(lost))) throw keptComments(lost);
      await invoke("comments_let_go", {
        workspace: args.workspace,
        lost,
        askedAt,
      });
    }
  }
}

/** Returns the new folder's path. */
export function createFolder(
  workspace: WorkspaceRoot,
  parent: string,
  name: string,
) {
  return editing<Edited<string>>("folder_create", { workspace, parent, name });
}

/** Returns the folder's new path. */
export function renameFolder(
  workspace: WorkspaceRoot,
  path: string,
  name: string,
) {
  return editing<Relocated<string>>("folder_rename", { workspace, path, name });
}

/** Returns the folder's new path. */
export function moveFolder(
  workspace: WorkspaceRoot,
  path: string,
  parent: string,
) {
  return editing<Relocated<string>>("folder_move", { workspace, path, parent });
}

/**
 * Deletes a folder, as it was `shown`. One holding any file but folder
 * settings is not deleted, and the answer says what it holds (#516), unless
 * the user confirmed just that (`confirmed`).
 */
export function deleteFolder(
  workspace: WorkspaceRoot,
  shown: Folder,
  confirmed: FolderContents | null,
) {
  return editing<FolderDeleted>("folder_delete", {
    workspace,
    shown,
    deletion: confirmed === null ? "ifEmpty" : { withContents: confirmed },
  });
}

/** Saves a folder's description over `shown`, the one shown before. */
export function setFolderDescription(
  workspace: WorkspaceRoot,
  path: string,
  shown: string | null,
  description: string,
) {
  return editing<Edited<null>>("folder_set_description", {
    workspace,
    path,
    shown,
    description: description.trim() === "" ? null : description,
  });
}

/** Saves the settings a folder sets for everything below it, made from
 * `shown`: only those that differ are written. */
export function saveFolderSettings(
  workspace: WorkspaceRoot,
  path: string,
  shown: Settings,
  settings: Settings,
) {
  return editing<Edited<null>>("folder_save_settings", {
    workspace,
    path,
    shown,
    settings,
  });
}

/** Adds and removes a folder's tags: what differs between `shown` and
 * `tags`. */
export function setFolderTags(
  workspace: WorkspaceRoot,
  path: string,
  shown: string[],
  tags: string[],
) {
  return editing<Edited<null>>("folder_set_tags", {
    workspace,
    path,
    shown,
    tags,
  });
}

/** The settings that apply to a host or folder, with their origins. */
export function resolveSettings(
  workspace: WorkspaceRoot,
  item: { kind: "host"; id: string } | { kind: "folder"; path: string },
) {
  return invoke<EffectiveSettings>("settings_resolve", { workspace, item });
}

/** Saves a host from a quick connection (#132): what it used, never a
 * secret. */
export function saveQuickHost(
  workspace: WorkspaceRoot,
  folder: string,
  name: string,
  quick: {
    address: string;
    protocol: "ssh" | "telnet";
    port: number;
    jumpHost: string | null;
    legacyCrypto: boolean;
    terminalType: TerminalType;
  },
) {
  return invoke<Edited<string>>("host_save_quick", {
    workspace,
    folder,
    name,
    ...quick,
  });
}

/** Returns the new host's id. */
export function createHost(
  workspace: WorkspaceRoot,
  folder: string,
  name: string,
  address: string,
) {
  return invoke<Edited<string>>("host_create", {
    workspace,
    folder,
    name,
    address,
  });
}

// --- CSV import (see `enodix_core::import::csv`) ---

/** The built-in host fields a CSV column can fill, by file key. */
export type HostField =
  | "name"
  | "address"
  | "vendor"
  | "platform"
  | "model"
  | "serial_number"
  | "site"
  | "building"
  | "room"
  | "rack"
  | "rack_unit"
  | "role"
  | "description";

/** The settings a CSV column can fill (#142). */
export type ImportSetting =
  | "protocol"
  | "port"
  | "credential_profile"
  | "jump_host"
  | "environment"
  | "legacy_crypto"
  | "terminal_type"
  | "logging"
  | "serial_port"
  | "baud_rate"
  | "data_bits"
  | "parity"
  | "stop_bits"
  | "flow_control";

/** What a CSV column fills. */
export type ColumnTarget =
  | { kind: "field"; field: HostField }
  | { kind: "custom"; key: string }
  | { kind: "tags" }
  | { kind: "folderPath" }
  | { kind: "setting"; setting: ImportSetting }
  /** The username: proposes credential profiles, one per username. */
  | { kind: "username" }
  | { kind: "ignore" };

/** The name the user gave the credential profile of a username. */
export interface ProfileChoice {
  username: string;
  name: string;
  /** How the profile logs in, for the imports that know (SSH config): a
   * username may then have a profile per login. */
  login?: ProfileLogin | null;
}

/** How a proposed profile logs in: the SSH agent, or a key file that stays
 * where it is. */
export type ProfileLogin =
  { kind: "agent" } | { kind: "keyFile"; path: string };

/** A credential profile the username column proposes. */
export interface ProposedProfile {
  username: string;
  suggestedName: string;
  /** How many rows give this username. */
  rows: number;
  /** How it logs in, when the import knows (SSH config). */
  login: ProfileLogin | null;
  /** The chosen name is a profile that exists with this username: nothing
   * is left to set up. */
  exists: boolean;
  /** Why the chosen name cannot be used; the rows of this username fail
   * until another is chosen. */
  problem: string | null;
}

/** A credential profile an import named on hosts, still to set up. */
export interface ProfileToSetUp {
  name: string;
  username: string;
  /** How many written hosts use it. */
  hosts: number;
  /** How it logs in, when the import knows (SSH config). */
  login: ProfileLogin | null;
  /** The import made the profile (a key file or the agent): nothing is
   * left to set up. */
  created: boolean;
}

/** A CSV file as read, before mapping. */
export interface CsvFileView {
  separator: "comma" | "semicolon";
  headers: string[];
  /** How many rows there are below the header. */
  rows: number;
  /** The first rows' values. */
  sample: string[][];
  /** The core's guess at a mapping, one per column. */
  suggested: ColumnTarget[];
}

export interface ReportEntry {
  /** The line in the file; null for the whole file (a password column). */
  line: number | null;
  name: string;
  host: string | null;
  reason: string | null;
}

export type PreviewOutcome =
  | { kind: "create"; id: string }
  | { kind: "exists"; id: string }
  | { kind: "skip"; reason: string }
  | { kind: "fail"; reason: string };

export interface ImportedHost {
  name: string;
  address: string;
  folder: string;
  fields: { field: HostField; value: string }[];
  /** The settings the import gives (port, jump host as a host id, ...);
   * null or empty: none. */
  settings: Settings;
  tags: string[];
  custom: CustomField[];
}

export interface PreviewRow {
  line: number;
  name: string;
  outcome: PreviewOutcome;
  host: ImportedHost | null;
  /** The username the row gives, when a column is mapped to it. */
  username: string | null;
}

export interface ImportPreview {
  rows: PreviewRow[];
  /** Folders the import would create, parents first. */
  newFolders: string[];
  /** Columns that are never written (passwords). */
  skippedColumns: ReportEntry[];
  /** The profiles the username column proposes (CSV only). */
  proposedProfiles: ProposedProfile[];
}

export interface ImportReport {
  created: ReportEntry[];
  /** Existing hosts the user confirmed to take the imported values. */
  updated: ReportEntry[];
  skipped: ReportEntry[];
  failed: ReportEntry[];
  createdFolders: string[];
  /** Written, but the workspace could not be reloaded afterwards: why. */
  reloadError: string | null;
  /** Credential profiles the written hosts name that are still to be set
   * up: an import stores no password, so it creates none. */
  profiles: ProfileToSetUp[];
  /** Files an SSH config import read besides the one it was given (its
   * `Include`s), with why one was not read. */
  files: ReportEntry[];
}

/** What importing a Nornir inventory would do. */
export interface NornirPreview {
  /** One per host of the hosts file, in file order. */
  hosts: NornirPreviewHost[];
  /** Never imported: passwords, usernames, connection options, ... */
  skipped: ReportEntry[];
  /** The folders the groups would make, parents first. */
  newFolders: string[];
  /** The port and platform some of them get from their group, by path; the
   * hosts below take them from the folder. */
  folderSettings: [string, { port: number | null; platform: string | null }][];
}

export interface NornirPreviewHost {
  /** The line of the host's key in the hosts file, if found. */
  line: number | null;
  name: string;
  outcome: PreviewOutcome;
  host: ImportedHost | null;
}

/** Asks for a Nornir inventory file; null if none was picked. */
export async function pickNornirFile(title: string): Promise<string | null> {
  const file = await open({
    title,
    filters: [
      { name: "YAML", extensions: ["yaml", "yml"] },
      { name: "All files", extensions: ["*"] },
    ],
  });
  return typeof file === "string" ? file : null;
}

/**
 * Reads a Nornir simple inventory and shows what importing it into `target`
 * would do; writes nothing. The import then uses what this read.
 */
export function previewNornir(
  workspace: WorkspaceRoot,
  hosts: string,
  groups: string | null,
  defaults: string | null,
  target: string,
  options: { ansible?: boolean; groupFolders?: "first" | "last" | null } = {},
) {
  return invoke<NornirPreview>("nornir_import_preview", {
    workspace,
    hosts,
    groups,
    defaults,
    target,
    options: {
      ansible: options.ansible ?? false,
      groupFolders: options.groupFolders ?? null,
    },
  });
}

/**
 * Runs the Nornir import the last preview showed (its files as read then,
 * into its target). Existing hosts are only written if their id is in
 * `replace`.
 */
export function importNornir(workspace: WorkspaceRoot, replace: string[]) {
  return invoke<Edited<ImportReport>>("nornir_import_run", {
    workspace,
    replace,
  });
}

/** One session of another tool's files, and what would become of it. */
export interface SessionPreviewHost {
  /** Its row: the line it starts on, or its place in the list. */
  line: number;
  /** Where it is in the tool's own list (`Lab/r1`). */
  source: string;
  name: string;
  outcome: PreviewOutcome;
  host: ImportedHost | null;
  username: string | null;
}

/** What importing the sessions read last would do. */
export interface SessionPreview {
  hosts: SessionPreviewHost[];
  /** What was left out of the sessions that would be imported. */
  skipped: ReportEntry[];
  newFolders: string[];
  proposedProfiles: ProposedProfile[];
}

/** Asks for the file or the folder of another tool's sessions; null if
 * none was picked. */
export async function pickSessionPath(
  directory: boolean,
  title: string,
): Promise<string | null> {
  const picked = await open({ title, directory });
  return typeof picked === "string" ? picked : null;
}

/** Reads another tool's sessions (`securecrt`, `mobaxterm`, `putty`: an empty
 * path is PuTTY's registry); returns how many there are. */
export function readSessions(tool: string, path: string) {
  return invoke<number>("session_import_read", { tool, path });
}

/** What importing the sessions of `tool` read last into `target` would do. */
export function previewSessions(
  workspace: WorkspaceRoot,
  tool: string,
  target: string,
  profiles: ProfileChoice[],
) {
  return invoke<SessionPreview>("session_import_preview", {
    workspace,
    tool,
    target,
    profiles,
  });
}

/** Imports the sessions of `tool` read last; existing hosts only if in
 * `replace`. */
export function importSessions(
  workspace: WorkspaceRoot,
  tool: string,
  target: string,
  profiles: ProfileChoice[],
  replace: string[],
) {
  return invoke<Edited<ImportReport>>("session_import_run", {
    workspace,
    tool,
    target,
    profiles,
    replace,
  });
}

/** What importing an OpenSSH config file would do. */
export interface SshConfigPreview {
  /** One per name of a Host line, in file order. */
  hosts: SshConfigPreviewHost[];
  /** Never imported: Match blocks, ProxyCommand, other keywords, and what of
   * a host's lines could not be kept. */
  skipped: ReportEntry[];
  /** The files `Include` lines named, with why one was not read. */
  included: ReportEntry[];
  /** The credential profiles the users propose. */
  proposedProfiles: ProposedProfile[];
}

export interface SshConfigPreviewHost {
  /** The line of the Host that gives the name. */
  line: number | null;
  /** The included file that line is in; null for the file given. */
  file: string | null;
  name: string;
  outcome: PreviewOutcome;
  host: ImportedHost | null;
  username: string | null;
  login: ProfileLogin | null;
  /** Said of a host the import makes for a hop of a ProxyJump. */
  note: string | null;
}

/** The user's own OpenSSH config file (`~/.ssh/config`) if it is there. */
export function defaultSshConfigPath() {
  return invoke<string | null>("ssh_config_default_path");
}

/** Asks for an OpenSSH config file; null if none was picked. */
export async function pickSshConfigFile(): Promise<string | null> {
  const file = await open({ title: "SSH config file to import" });
  return typeof file === "string" ? file : null;
}

/**
 * Reads an OpenSSH config file and shows what importing its hosts into
 * `target` would do; writes nothing. The import then uses what this read.
 * With no `path` the file read last is used again (a profile was named).
 */
export function previewSshConfig(
  workspace: WorkspaceRoot,
  path: string | null,
  target: string,
  profiles: ProfileChoice[],
) {
  return invoke<SshConfigPreview>("ssh_config_import_preview", {
    workspace,
    path,
    target,
    profiles,
  });
}

/**
 * Runs the SSH config import the last preview showed (the file as read
 * then, into its target). Existing hosts are only written if their id is
 * in `replace`.
 */
export function importSshConfig(
  workspace: WorkspaceRoot,
  profiles: ProfileChoice[],
  replace: string[],
) {
  return invoke<Edited<ImportReport>>("ssh_config_import_run", {
    workspace,
    profiles,
    replace,
  });
}

/** Asks for a CSV file to import; null if none was picked. */
export async function pickCsvFile(): Promise<string | null> {
  const file = await open({
    title: "CSV file to import",
    filters: [
      { name: "CSV", extensions: ["csv", "txt"] },
      { name: "All files", extensions: ["*"] },
    ],
  });
  return typeof file === "string" ? file : null;
}

/** Reads a CSV file for importing; the preview and import then use it. */
export function readCsv(path: string) {
  return invoke<CsvFileView>("csv_import_read", { path });
}

/** What importing the CSV file read last would do; writes nothing. */
export function previewCsv(
  workspace: WorkspaceRoot,
  mapping: ColumnTarget[],
  target: string,
  splitPort: boolean,
  profiles: ProfileChoice[],
) {
  return invoke<ImportPreview>("csv_import_preview", {
    workspace,
    mapping,
    target,
    splitPort,
    profiles,
  });
}

/** One of the fields filling in from devices sets. */
export type EnrichField = "vendor" | "model" | "serial_number" | "os_version";

/** One field a host would get from its device. */
export interface FieldChange {
  field: EnrichField;
  /** `new`: the field is empty; `replace`: it has another typed value. */
  kind: "new" | "replace";
  current: string | null;
  value: string;
}

/** What filling in would do to one host. */
export interface EnrichPreviewHost {
  id: string;
  name: string;
  outcome:
    | { kind: "changes" }
    | { kind: "unchanged" }
    | { kind: "skipped"; reason: string }
    | { kind: "failed"; reason: string };
  changes: FieldChange[];
}

export interface EnrichPreview {
  hosts: EnrichPreviewHost[];
}

export interface EnrichReportedHost {
  id: string;
  name: string;
  /** The fields written. */
  fields: EnrichField[];
  /** The fields whose typed value was kept (the host was not ticked). */
  kept: EnrichField[];
  reason: string | null;
}

export interface EnrichReport {
  filled: EnrichReportedHost[];
  unchanged: EnrichReportedHost[];
  skipped: EnrichReportedHost[];
  failed: EnrichReportedHost[];
  reloadError: string | null;
}

/** What filling in the facts of the kept run `run` would change. */
export function previewEnrich(workspace: WorkspaceRoot, run: string) {
  return invoke<EnrichPreview>("enrich_preview", { workspace, run });
}

/**
 * Fills in the preview made last of `run`: empty fields, and typed values
 * only on the hosts in `replace`.
 */
export function applyEnrich(
  workspace: WorkspaceRoot,
  run: string,
  replace: string[],
) {
  return invoke<Edited<EnrichReport>>("enrich_apply", {
    workspace,
    run,
    replace,
  });
}

/**
 * Imports the CSV file read last into `target`. Existing hosts are only
 * written if their id is in `replace`.
 */
export function importCsv(
  workspace: WorkspaceRoot,
  mapping: ColumnTarget[],
  target: string,
  splitPort: boolean,
  profiles: ProfileChoice[],
  replace: string[],
) {
  return invoke<Edited<ImportReport>>("csv_import_run", {
    workspace,
    mapping,
    target,
    splitPort,
    profiles,
    replace,
  });
}

/** Returns the host's new id. */
export function renameHost(workspace: WorkspaceRoot, id: string, name: string) {
  return editing<Relocated<string>>("host_rename", { workspace, id, name });
}

/** Returns the host's new id. */
export function moveHost(workspace: WorkspaceRoot, id: string, folder: string) {
  return editing<Relocated<string>>("host_move", { workspace, id, folder });
}

export function deleteHost(workspace: WorkspaceRoot, shown: Host) {
  return editing<Edited<null>>("host_delete", { workspace, shown });
}

// --- Several hosts at once (#147; see `enodix_core::workspace::bulk`) ---

/** The hosts an action on several is about. */
export type HostSelection =
  | { kind: "hosts"; ids: string[] }
  /** Every host in the folder and the folders below it. */
  | { kind: "folder"; path: string };

/** What connecting to a selection comes to; the core counts. */
export interface ConnectPlan {
  /** The hosts to open a tab for, in tree order. */
  hosts: string[];
  /** Hosts of the selection the workspace no longer has. */
  missing: string[];
  /** Those of `hosts` that are production or reached through one. */
  production: string[];
  /** More hosts than this asks first. */
  askAbove: number;
  asksForCount: boolean;
}

/** One setting to write to hosts; a null value removes it. */
export interface SettingEdit {
  setting: ImportSetting;
  value: string | null;
}

/** The files writing a setting would change. */
export interface SettingPlan {
  willChange: string[];
  unchanged: string[];
}

/** A host an action did not do, and why. */
export interface HostFailure {
  host: string;
  reason: string;
}

export interface SettingWritten {
  written: string[];
  unchanged: string[];
  failed: HostFailure[];
}

export interface HostsDeleted {
  deleted: string[];
  failed: HostFailure[];
}

export async function connectPlan(
  workspace: WorkspaceRoot,
  selection: HostSelection,
) {
  await hostSavesDone();
  return invoke<ConnectPlan>("hosts_connect_plan", { workspace, selection });
}

export async function settingPlan(
  workspace: WorkspaceRoot,
  ids: string[],
  edit: SettingEdit,
) {
  await hostSavesDone();
  return invoke<SettingPlan>("hosts_setting_plan", { workspace, ids, edit });
}

export function writeSetting(
  workspace: WorkspaceRoot,
  ids: string[],
  setting: SettingEdit,
) {
  return editing<Edited<SettingWritten>>("hosts_setting_write", {
    workspace,
    ids,
    setting,
  });
}

/** The answer's result lists the hosts that could not be moved. */
export function moveHosts(
  workspace: WorkspaceRoot,
  ids: string[],
  folder: string,
) {
  return editing<Relocated<HostFailure[]>>("hosts_move", {
    workspace,
    ids,
    folder,
  });
}

export function deleteHosts(workspace: WorkspaceRoot, shown: Host[]) {
  return editing<Edited<HostsDeleted>>("hosts_delete", { workspace, shown });
}

/** Saves a host's fields (not its name or place: see rename and move) over
 * `shown`, the host as listed when `host` was made from it. */
export function saveHost(workspace: WorkspaceRoot, shown: Host, host: Host) {
  return editing<Edited<null>>("host_save", { workspace, shown, host });
}

/** The hosts matching every word of `query`, best first. */
export function searchHosts(query: string, limit: number) {
  return invoke<SearchResults>("workspace_search", { query, limit });
}

export function applyFilter(workspace: WorkspaceRoot, filter: SavedFilter) {
  return invoke<FilterView>("filter_apply", { workspace, filter });
}

/** What "Export hosts…" saved: how many hosts, and what could not be written. */
export interface HostsSaved {
  hosts: number;
  leftOut: string[];
}

/**
 * Writes the hosts `filter` shows to `path` (JSON for a `.json` name, else
 * CSV in the import's columns).
 */
export async function exportHostsTo(
  workspace: WorkspaceRoot,
  filter: SavedFilter,
  path: string,
) {
  await hostSavesDone();
  return invoke<HostsSaved>("hosts_export", { workspace, filter, path });
}

/** Saves a filter in place of `shown`, the one listed before, or as a new
 * one. */
export function saveFilter(
  workspace: WorkspaceRoot,
  shown: SavedFilter | null,
  filter: SavedFilter,
) {
  return editing<Edited<null>>("filter_save", { workspace, shown, filter });
}

export function deleteFilter(workspace: WorkspaceRoot, shown: SavedFilter) {
  return editing<Edited<null>>("filter_delete", { workspace, shown });
}

/** What to highlight in each line, by the open workspace's rules. */
export function highlightLines(lines: string[]) {
  return invoke<HighlightSpan[][]>("highlight_lines", { lines });
}

/** The built-in highlight rules (for when no workspace is open). */
export function builtInHighlightRules() {
  return invoke<ListedRule[]>("highlight_built_in_rules");
}

/** Saves a rule in place of `shown`, the one the form was last shown, or as a
 * new one. */
export function saveHighlightRule(
  workspace: WorkspaceRoot,
  shown: HighlightRule | null,
  rule: HighlightRule,
) {
  return editing<Edited<null>>("highlight_rule_save", {
    workspace,
    shown,
    rule,
  });
}

/** Deletes a workspace rule, or a built-in rule's changes. */
export function deleteHighlightRule(
  workspace: WorkspaceRoot,
  shown: HighlightRule,
) {
  return editing<Edited<null>>("highlight_rule_delete", { workspace, shown });
}

/**
 * What saving a platform definition did about its approval on this
 * computer (#212): as built in it needs none; else it is approved as saved,
 * or not, with why.
 */
export type SavedPlatform =
  | { approval: "builtIn" }
  | { approval: "approved" }
  | { approval: "notApproved"; reason: string };

/**
 * Saves a platform definition in place of `shown`, the one the form was last
 * shown, or as a new one. `opened`: the one the form was filled from, which
 * differs once the user kept their own over a changed file; it decides on the
 * approval.
 */
export function savePlatform(
  workspace: WorkspaceRoot,
  opened: PlatformDefinition | null,
  shown: PlatformDefinition | null,
  definition: PlatformDefinition,
) {
  return editing<Edited<SavedPlatform>>("platform_save", {
    workspace,
    opened,
    shown,
    definition,
  });
}

/** Deletes a workspace platform definition, or resets a built-in one. */
export function deletePlatform(
  workspace: WorkspaceRoot,
  shown: PlatformDefinition,
) {
  return editing<Edited<null>>("platform_delete", { workspace, shown });
}

/** The snippets with every word of `query` in their name, group or text. */
export function findSnippets(query: string) {
  return invoke<Snippet[]>("snippet_find", { query });
}

/** Saves a snippet in place of `shown`, the one the editor was last shown, or
 * as a new one. The result: the snippet as the file holds it. */
export function saveSnippet(
  workspace: WorkspaceRoot,
  shown: Snippet | null,
  snippet: Snippet,
) {
  return editing<Edited<Snippet>>("snippet_save", {
    workspace,
    shown,
    snippet,
  });
}

export function deleteSnippet(workspace: WorkspaceRoot, shown: Snippet) {
  return editing<Edited<null>>("snippet_delete", { workspace, shown });
}

/**
 * Saves a job in place of `shown`, the one listed before, or as a new one. The
 * result: what a rename did to the job's schedules (#329), if anything.
 */
export function saveJob(
  workspace: WorkspaceRoot,
  shown: SavedJob | null,
  job: SavedJob,
) {
  return editing<Edited<string | null>>("saved_job_save", {
    workspace,
    shown,
    job,
  });
}

/** Deletes a saved job; the result: its schedules removed too (#329). */
export function deleteJob(workspace: WorkspaceRoot, shown: SavedJob) {
  return editing<Edited<string | null>>("saved_job_delete", {
    workspace,
    shown,
  });
}

/**
 * The variables of `step`'s answers a saved job does not keep, as their
 * names look like secrets (#126): they are asked at each run.
 */
export function secretAnswers(step: JobStep) {
  return invoke<string[]>("saved_job_secret_answers", { step });
}

/**
 * The lines of the snippet `name` for the session `id` to the inventory host
 * `host` (null: no inventory host), its variables filled from the host's
 * fields and then from `answers`; or the variables still to ask for.
 */
export function expandSnippet(
  workspace: WorkspaceRoot,
  id: number,
  name: string,
  host: string | null,
  answers: Record<string, string>,
) {
  return invoke<Expansion>("snippet_expand", {
    workspace,
    id,
    name,
    host,
    answers,
  });
}

/**
 * The snippet `name` for the session `id`, filled from its host while the
 * open workspace is its own (the shell knows it, #86), then `answers`.
 */
export function expandSnippetForSession(
  workspace: WorkspaceRoot,
  id: number,
  name: string,
  answers: Record<string, string>,
) {
  return invoke<Expansion>("session_snippet_expand", {
    workspace,
    id,
    name,
    answers,
  });
}

/** Lets the snippet of `question` run in the shells of this computer from now
 * on; refused, with the reason, if it changed since it was shown. */
export function approveSnippetHere(
  workspace: WorkspaceRoot,
  question: LocalSnippetQuestion,
) {
  const { name, digest } = question;
  return invoke<void>("snippet_approve_here", { workspace, name, digest });
}

/** A snippet made ready for each member of the multi-send group. */
export type GroupExpansion =
  { kind: "lines"; members: string[][] } | { kind: "missing"; names: string[] };

/**
 * The snippet `name` for each member of the multi-send group: `hosts` holds
 * each member's live host (null: none, it gets only the answers).
 */
export function expandSnippetForGroup(
  workspace: WorkspaceRoot,
  name: string,
  hosts: (string | null)[],
  answers: Record<string, string>,
) {
  return invoke<GroupExpansion>("snippet_expand_group", {
    workspace,
    name,
    hosts,
    answers,
  });
}

export function findFolder(tree: Folder, path: string): Folder | null {
  if (path === "") return tree;
  let folder: Folder | undefined = tree;
  for (const name of path.split("/")) {
    folder = folder.folders.find((child) => child.name === name);
    if (!folder) return null;
  }
  return folder;
}

export function findHost(tree: Folder, id: string): Host | null {
  const slash = id.lastIndexOf("/");
  const folder = findFolder(tree, slash < 0 ? "" : id.slice(0, slash));
  return folder?.hosts.find((host) => host.id === id) ?? null;
}

/** The folder path a host or folder is in. */
export function parentPath(path: string): string {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? "" : path.slice(0, slash);
}

/** Every host of the tree, depth first. */
export function allHosts(tree: Folder): Host[] {
  return [...tree.hosts, ...tree.folders.flatMap(allHosts)];
}

/** Every host's name, by id. */
export function hostNames(tree: Folder): Map<string, string> {
  return new Map(allHosts(tree).map(({ id, name }) => [id, name]));
}

/** Every folder of the tree, root first, depth first. */
export function allFolders(tree: Folder): Folder[] {
  return [tree, ...tree.folders.flatMap(allFolders)];
}
