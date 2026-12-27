<script lang="ts">
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";
  import Info from "@lucide/svelte/icons/info";
  import X from "@lucide/svelte/icons/x";
  import { approvalChanges, approvalsChanged } from "./approvals.svelte";
  import Button from "./Button.svelte";
  import ForwardsSetting from "./ForwardsSetting.svelte";
  import IconButton from "./IconButton.svelte";
  import {
    heldOr,
    heldSetting,
    heldSettingsOf,
    policy,
    type Held,
  } from "./policy.svelte";
  import {
    describeOrigin,
    inventory,
    isOwn,
    platformDefinition,
    type Item,
    workspaceHere,
  } from "./inventory.svelte";
  import { tick } from "svelte";
  import { profileNames, profiles } from "./profiles.svelte";
  import { proxyCommandProblem, proxyProblem } from "./proxy";
  import { jumpHostOf } from "./ways";
  import { openView } from "./views";
  import { serialPorts, type SerialPortInfo } from "./session";
  import {
    MAX_BACKUP_KEEP_DAYS,
    MAX_LOG_KEEP_DAYS,
    MAX_LOG_MAX_SIZE_MIB,
    MAX_ANTI_IDLE_SEND_BYTES,
    MAX_BREAK_SEQUENCE_BYTES,
    MAX_BACKUP_KEEP_VERSIONS,
    MAX_INTERVAL_SECONDS,
    MAX_KEEPALIVE_MAX,
    MAX_PASTE_LINE_DELAY_MS,
    MAX_PASTE_WAIT_PROMPT_SECS,
    UNVERIFIED,
    approveRetention,
    deleteHeldRetention,
    retentionAsks,
    type Effective,
    type RetentionAsk,
    type Interval,
    type EffectiveSettings,
    type Folder,
    type Origin,
    type Settings,
  } from "./workspace";

  interface Props {
    item: Item;
    /** What the host or folder sets itself. */
    settings: Settings;
    /** The settings as saved, when `settings` holds unsaved edits (the
     * host editor, #10): an edited setting says so instead of what applied
     * before the edit. */
    saved?: Settings;
    /** What applies to it (null while loading). */
    effective: EffectiveSettings | null;
    /** Host ids a jump host can be chosen from. */
    hostIds: string[];
    onchange: (change: (current: Settings) => Settings) => Promise<void>;
    /**
     * Which settings: the device's (platform), or the connection's (with
     * the serial line and web links). The details sheet puts each in its
     * own section, under its own heading.
     */
    part: "device" | "connection";
  }

  let { item, settings, saved, effective, hostIds, onchange, part }: Props =
    $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const uid = $props.id();
  /** Which groups of inherited settings are shown, by group. */
  let inheritedShown = $state<Record<string, boolean>>({});
  /** Whose help note is open, by setting. */
  let noteShown = $state<Record<string, boolean>>({});
  /** The serial line was asked for, though nothing says it is used. */
  let serialAsked = $state(false);

  /** Settings whose value is being overridden (the input is shown), by key. */
  let overriding = $state<Record<string, boolean>>({});
  /** Why a setting's value was refused, by key; shown under its field. */
  let errors = $state<Record<string, string>>({});

  type Options = readonly (readonly [string, string])[];

  interface Row {
    key: string;
    label: string;
    input:
      | { kind: "choice"; options: Options }
      | { kind: "number"; min: number; max: number; list?: string }
      | { kind: "text"; list?: string };
    /** What the item sets, as the control shows it; "" when unset. */
    own: (settings: Settings) => string;
    /** The settings with this one changed; "" clears it. */
    set: (settings: Settings, value: string) => Settings;
    effective: (settings: EffectiveSettings) => Effective<unknown> | null;
    /** Where a value is that cannot be read and keeps everything below from
     * connecting (#620): nothing applies in its place. */
    refuses?: (settings: EffectiveSettings) => Origin | null;
    /** What applies when nothing sets it and there is no default. */
    unset?: string;
    /** What the user should know about the setting, shown under it. */
    note?: string;
    /** The note where the organisation's policy decides the setting, if
     * another fits. */
    noteHeld?: string;
    /** The note is a warning, shown whenever the setting is. */
    warns?: boolean;
    /** Why a value cannot be used, when that is plain to see. */
    validate?: (value: string) => string | null;
  }

  const ON_OFF: Options = [
    ["on", "On"],
    ["off", "Off"],
  ];
  const LOGGED =
    "Every session is saved as a text file on this computer, outside the workspace. " +
    "Logs can contain secrets shown on screen, such as passwords, keys or " +
    "configurations a device prints.";
  const flag = (value: boolean | null) =>
    value === null ? "" : value ? "on" : "off";
  const toFlag = (value: string) => (value === "" ? null : value === "on");
  const toNumber = (value: string) =>
    value.trim() === "" ? null : Number(value);
  const toText = (value: string) => (value.trim() === "" ? null : value);
  /** A number of seconds, or off: as the settings files write it. */
  const interval = (value: Interval | null) =>
    value === null ? "" : String(value);
  const toInterval = (value: string): Interval | null => {
    const text = value.trim();
    if (text === "") return null;
    return /^off$/i.test(text) ? "off" : Number(text);
  };
  const checkInterval = (label: string) => (value: string) => {
    const text = value.trim();
    if (text === "" || /^off$/i.test(text)) return null;
    const number = Number(text);
    return Number.isInteger(number) &&
      number >= 1 &&
      number <= MAX_INTERVAL_SECONDS
      ? null
      : `${label} must be a number of seconds from 1 to ${MAX_INTERVAL_SECONDS}, or off.`;
  };
  /** The anti-idle string as the field shows it: control characters as
   * \r, \n and \t, and a backslash doubled. */
  const escapeSend = (value: string | null) =>
    (value ?? "")
      .replace(/\\/g, "\\\\")
      .replace(/\r/g, "\\r")
      .replace(/\n/g, "\\n")
      .replace(/\t/g, "\\t");
  const unescapeSend = (value: string) =>
    value === ""
      ? null
      : value.replace(/\\([\\rnt])/g, (_, c: string) =>
          c === "r" ? "\r" : c === "n" ? "\n" : c === "t" ? "\t" : "\\",
        );
  /** A break sequence as the field shows it: any other control character
   * as \xNN too. */
  const escapeBreak = (value: string | null) =>
    escapeSend(value).replace(
      /[\x00-\x1f\x7f]/g,
      (c) => `\\x${c.charCodeAt(0).toString(16).padStart(2, "0")}`,
    );
  const unescapeBreak = (value: string) =>
    value === ""
      ? null
      : value.replace(
          /\\(?:x([0-7][0-9a-f])|[\\rnt])/gi,
          (all, hex?: string) =>
            hex ? String.fromCharCode(parseInt(hex, 16)) : unescapeSend(all)!,
        );
  const show = (value: unknown) =>
    typeof value === "boolean" ? (value ? "on" : "off") : String(value);

  const device: Row[] = [
    {
      key: "platform",
      label: "Platform",
      input: { kind: "text", list: "platforms" },
      own: (s) => s.platform ?? "",
      set: (s, v) => ({ ...s, platform: toText(v) }),
      effective: (e) => e.platform,
      unset: "none",
    },
  ];

  /**
   * Offered for the platform setting: the usable definitions, then every
   * other platform the workspace names that finds none.
   */
  const platformNames = $derived.by(() => {
    const defined = (inventory.workspace?.platforms ?? [])
      .filter((listed) => listed.error === null)
      .map((listed) => listed.definition.name);
    const names = new Set<string>();
    const walk = (folder: Folder) => {
      if (folder.settings.platform) names.add(folder.settings.platform);
      for (const host of folder.hosts) {
        if (host.settings.platform) names.add(host.settings.platform);
      }
      folder.folders.forEach(walk);
    };
    if (inventory.workspace) walk(inventory.workspace.tree);
    const others = [...names]
      .filter((name) => platformDefinition(name) === null)
      .sort((a, b) => a.localeCompare(b));
    return [...defined, ...others];
  });

  /** The definitions no real device has been tried with (#86). */
  const unverified = $derived(
    new Set(
      (inventory.workspace?.platforms ?? [])
        .filter((listed) => listed.unverified)
        .map((listed) => listed.definition.name),
    ),
  );

  /** The definition the platform that applies finds, if one applies. */
  const platformMatch = $derived.by(() => {
    const platform = effective?.platform?.value;
    if (!platform) return null;
    const found = platformDefinition(platform);
    return {
      platform,
      definition: found?.usable ? found.definition : null,
      broken: found && !found.usable ? found.definition : null,
    };
  });

  const connection: Row[] = [
    {
      key: "protocol",
      label: "Default protocol",
      input: {
        kind: "choice",
        options: [
          ["ssh", "SSH"],
          ["telnet", "Telnet"],
          ["raw", "Raw TCP (set the port)"],
          ["serial", "Serial"],
        ],
      },
      own: (s) => s.protocol ?? "",
      set: (s, v) => ({ ...s, protocol: (v || null) as Settings["protocol"] }),
      effective: (e) => e.protocol,
    },
    {
      key: "port",
      label: "Port",
      input: { kind: "number", min: 1, max: 65535 },
      own: (s) => s.port?.toString() ?? "",
      set: (s, v) => ({ ...s, port: toNumber(v) }),
      effective: (e) => e.port,
      unset: "the protocol's default",
    },
    {
      key: "credential_profile",
      label: "Credential profile",
      input: { kind: "text", list: "credential-profiles" },
      own: (s) => s.credential_profile ?? "",
      set: (s, v) => ({ ...s, credential_profile: toText(v) }),
      effective: (e) => e.credential_profile,
      unset: "none",
      note:
        "The login to use: the name of a profile in the Logins view, or " +
        "a new name, set up the first time you connect. Without one, the " +
        "login is asked at each connection.",
    },
    {
      key: "jump_host",
      label: "Jump host",
      input: { kind: "text", list: "jump-hosts" },
      own: (s) => s.jump_host ?? "",
      set: (s, v) => ({ ...s, jump_host: toText(v) }),
      effective: (e) => e.jump_host,
      refuses: (e) => e.unusable_jump_host,
      unset: "none (direct)",
      note:
        "Another host of the workspace, named by its id (folder and file, " +
        "as the list offers).",
    },
    {
      key: "proxy",
      label: "Proxy",
      input: { kind: "text" },
      own: (s) => s.proxy ?? "",
      set: (s, v) => ({ ...s, proxy: toText(v) }),
      effective: (e) => e.proxy,
      refuses: (e) => e.unusable_proxy,
      unset: "none (direct)",
      validate: proxyProblem,
      note:
        "A SOCKS5 or HTTP proxy this computer connects through: " +
        "socks5://host:port or http://host:port, or off to connect directly " +
        "whatever a folder says. It carries the first connection only: to the " +
        "host, or to its first jump host. The device's name is looked up by " +
        "the proxy. SSH, telnet, files, jobs and script tunnels all use it; " +
        "the system's ssh client only behind a jump host.",
    },
    {
      key: "proxy_command",
      label: "Proxy command",
      input: { kind: "text" },
      own: (s) => s.proxy_command ?? "",
      set: (s, v) => ({ ...s, proxy_command: toText(v) }),
      effective: (e) => e.proxy_command,
      refuses: (e) => e.unusable_proxy,
      unset: "none",
      validate: proxyCommandProblem,
      note:
        "Instead of a proxy: a program on this computer that carries the " +
        "first connection over its input and output, as ssh -W %h:%p bastion " +
        "or nc %h %p does. %h, %p and %r are the host, port and user. It " +
        "never runs in a shell, and runs only once you approve this exact " +
        "program and arguments on this computer; a change asks again. A " +
        "quick connection never runs one, and the system's ssh client only " +
        "behind a jump host.",
    },
    {
      key: "proxy_login",
      label: "Proxy login",
      input: { kind: "text", list: "secret-names" },
      own: (s) => s.proxy_login ?? "",
      set: (s, v) => ({ ...s, proxy_login: toText(v) }),
      effective: (e) => e.proxy_login,
      unset: "none",
      note:
        "The name of a secret in the Logins view holding the proxy's " +
        "login as username:password; the login itself is never written in " +
        "the workspace. Both SOCKS5 and HTTP proxies are sent it " +
        "unencrypted: anyone on the network between this computer and the " +
        "proxy can read it (the SSH session itself stays encrypted). Use a " +
        "login that is only for the proxy.",
    },
    {
      key: "legacy_crypto",
      label: "Legacy crypto",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.legacy_crypto),
      set: (s, v) => ({ ...s, legacy_crypto: toFlag(v) }),
      effective: (e) => e.legacy_crypto,
    },
    {
      key: "agent_forwarding",
      label: "Agent forwarding",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.agent_forwarding),
      set: (s, v) => ({ ...s, agent_forwarding: toFlag(v) }),
      effective: (e) => e.agent_forwarding,
      note:
        "SSH sessions ask to forward your SSH agent to the device, so you " +
        "can hop on from it with your keys. Each computer asks its user " +
        "before the login, unless they chose to always forward to this " +
        "host: the workspace alone never turns it on. Anyone with " +
        "administrator rights on the device can use the keys while the " +
        "session is open.",
    },
    {
      key: "x11_forwarding",
      label: "X11 forwarding",
      input: {
        kind: "choice",
        options: [
          ["off", "Off"],
          ["limited", "Limited"],
          ["full", "Full"],
        ],
      },
      own: (s) => s.x11_forwarding ?? "",
      set: (s, v) => ({
        ...s,
        x11_forwarding: (v || null) as Settings["x11_forwarding"],
      }),
      effective: (e) => e.x11_forwarding,
      note:
        "SSH sessions show the windows of the device's graphical programs on " +
        "this computer, which needs an X server here (on Windows, one such " +
        "as VcXsrv). Each computer asks its user before the login. Limited: " +
        "the device cannot see your other windows or type into them, but it " +
        "can read what you copy and take over the keyboard. Full: it can do " +
        "all that a program you run here can.",
    },
    {
      key: "answer_login",
      label: "Answer the login (telnet, serial)",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.answer_login),
      set: (s, v) => ({ ...s, answer_login: toFlag(v) }),
      effective: (e) => e.answer_login,
      note:
        "Telnet and serial sessions answer the device's own username and " +
        "password questions from the credential profile: once each, only " +
        "while the device's first output asks them as a whole line, never " +
        "after its prompt or once you type. A password goes to a changed " +
        "address or serial port only after you confirm it.",
    },
    {
      key: "enter_enable",
      label: "Enter enable mode (telnet, serial)",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.enter_enable),
      set: (s, v) => ({ ...s, enter_enable: toFlag(v) }),
      effective: (e) => e.enter_enable,
      note:
        "After a login it answered, the session sends the platform's " +
        "privilege command (enable) at the device's first user-mode " +
        "prompt and answers its password question with the profile's " +
        "enable secret, once. Needs a platform with a privilege command " +
        "and its password question, an enable secret in the profile, and " +
        "the login answered; stops as soon as you type. The first > prompt " +
        "is taken to be the device's: leave it off where the login hops " +
        "on to another device.",
    },
    {
      key: "connect_timeout",
      label: "Connect timeout (seconds)",
      input: { kind: "number", min: 1, max: 3600 },
      own: (s) => s.connect_timeout?.toString() ?? "",
      set: (s, v) => ({ ...s, connect_timeout: toNumber(v) }),
      effective: (e) => e.connect_timeout,
    },
    {
      key: "keepalive",
      label: "Keepalive (seconds, or off)",
      input: { kind: "text" },
      own: (s) => interval(s.keepalive),
      set: (s, v) => ({ ...s, keepalive: toInterval(v) }),
      effective: (e) => e.keepalive,
      unset: "one per connect timeout",
      validate: checkInterval("Keepalive"),
      note:
        "How long an SSH session may hear nothing from the device before it asks " +
        "whether the link still answers. Without a setting, as often as the " +
        "connect timeout. Off sends none, so a link that goes silent is never " +
        "noticed: the terminal just stops answering. Applies to the next " +
        "connection; telnet checks its link by itself.",
    },
    {
      key: "keepalive_max",
      label: "Keepalives that may go unanswered",
      input: { kind: "number", min: 1, max: MAX_KEEPALIVE_MAX },
      own: (s) => s.keepalive_max?.toString() ?? "",
      set: (s, v) => ({ ...s, keepalive_max: toNumber(v) }),
      effective: (e) => e.keepalive_max,
      note:
        "The session is lost once this many keepalives in a row went unanswered " +
        "(unless set, as many as fit in 3 minutes, and at least 2: some devices " +
        "answer none while a long command runs). Lower it to notice a dead " +
        "link sooner.",
    },
    {
      key: "anti_idle",
      label: "Anti-idle (seconds, or off)",
      input: { kind: "text" },
      own: (s) => interval(s.anti_idle),
      set: (s, v) => ({ ...s, anti_idle: toInterval(v) }),
      effective: (e) => e.anti_idle,
      validate: checkInterval("Anti-idle"),
      note:
        "After this many seconds without you typing, the session sends the device " +
        "something, so that a device that logs you out after a while without input " +
        "does not. SSH and telnet only: a serial line ignores it. Without " +
        "a string below, it is nothing the device shows (an SSH request that asks " +
        "for no answer, a telnet NOP). Off by default. Applies to the next " +
        "connection.",
    },
    {
      key: "anti_idle_send",
      label: "Anti-idle string",
      input: { kind: "text" },
      own: (s) => escapeSend(s.anti_idle_send),
      set: (s, v) => ({ ...s, anti_idle_send: unescapeSend(v) }),
      effective: (e) =>
        e.anti_idle_send && {
          ...e.anti_idle_send,
          value: escapeSend(e.anti_idle_send.value),
        },
      unset: "nothing the device shows",
      warns: true,
      validate: (value) =>
        new TextEncoder().encode(unescapeSend(value) ?? "").length >
        MAX_ANTI_IDLE_SEND_BYTES
          ? `The anti-idle string can be at most ${MAX_ANTI_IDLE_SEND_BYTES} bytes.`
          : null,
      note:
        "Typed into the device at each interval, exactly as if you typed it: " +
        "a carriage return (\\r) runs whatever is on the command line. Write " +
        "\\r, \\n, \\t for those keys and \\\\ for a backslash. Choose " +
        "something harmless, such as a single space. It is " +
        "never sent to a session in the multi-send group or while a snippet's " +
        "steps run, and never in a job. A serial line ignores it.",
    },
    {
      key: "break_sequence",
      label: "Break sequence (SSH, raw TCP)",
      input: { kind: "text" },
      own: (s) => escapeBreak(s.break_sequence),
      set: (s, v) => ({ ...s, break_sequence: unescapeBreak(v) }),
      effective: (e) =>
        e.break_sequence && {
          ...e.break_sequence,
          value: escapeBreak(e.break_sequence.value),
        },
      unset: "none, so there is no Send break",
      warns: true,
      validate: (value) =>
        new TextEncoder().encode(unescapeBreak(value) ?? "").length >
        MAX_BREAK_SEQUENCE_BYTES
          ? `The break sequence can be at most ${MAX_BREAK_SEQUENCE_BYTES} bytes.`
          : null,
      note:
        "What the console server takes for a break on the device's line, such as " +
        "~b: Send break types it into an SSH or raw TCP session, exactly as if " +
        "you typed it, and shows it to you before the first time. Write \\r, " +
        "\\n, \\t for those keys, \\x1d for a control character and \\\\ for a " +
        "backslash. Telnet and serial sessions send a break of their own and " +
        "ignore it. Applies to the next connection.",
    },
    {
      key: "logging",
      label: "Logging",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.logging),
      set: (s, v) => ({ ...s, logging: toFlag(v) }),
      effective: (e) => e.logging,
      note: `${LOGGED} Turn logging off for sensitive devices.`,
      noteHeld: LOGGED,
    },
    {
      key: "verify_uploads",
      label: "Check uploads on the device",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.verify_uploads),
      set: (s, v) => ({ ...s, verify_uploads: toFlag(v) }),
      effective: (e) => e.verify_uploads,
      note:
        "After an upload (the Files tab, a file job) the app runs the platform's " +
        "checksum command on the device and compares its answer with the file's " +
        "checksum. The platform definition says which command; a platform with " +
        "none is not checked. Turn it off for a device that is slow to hash large " +
        "files or that must not be sent commands out of sight.",
    },
    {
      key: "encoding",
      label: "Character encoding",
      input: {
        kind: "choice",
        options: [
          ["utf-8", "UTF-8"],
          ["iso-8859-1", "ISO 8859-1 (Latin-1)"],
          ["windows-1252", "Windows-1252"],
          ["cp437", "CP437 (DOS line drawing)"],
        ],
      },
      own: (s) => s.encoding ?? "",
      set: (s, v) => ({
        ...s,
        encoding: (v || null) as Settings["encoding"],
      }),
      effective: (e) => e.encoding,
      note:
        "How the device's bytes stand for characters. The terminal and the session " +
        "log always show UTF-8; what the device sends is converted, and what you " +
        "type is converted to the device's encoding (a character it lacks becomes " +
        "?). Applies to the next connection; jobs and backups still read UTF-8.",
    },
    {
      key: "auto_reconnect",
      label: "Reconnect automatically",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.auto_reconnect),
      set: (s, v) => ({ ...s, auto_reconnect: toFlag(v) }),
      effective: (e) => e.auto_reconnect,
      note:
        "A session that drops tries again by itself, waiting longer each time, with " +
        "the count shown; any key stops it. It never repeats a refused login " +
        "(accounts lock) and never answers a host-key question.",
    },
    {
      key: "log_timestamps",
      label: "Log timestamps",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.log_timestamps),
      set: (s, v) => ({ ...s, log_timestamps: toFlag(v) }),
      effective: (e) => e.log_timestamps,
      note:
        "Writes the time before each line of the session log (the zone is set by " +
        "Log time zone), for change " +
        "records and incident timelines. Has no effect while logging is off.",
    },
    {
      key: "log_time_zone",
      label: "Log time zone",
      input: {
        kind: "choice",
        options: [
          ["local", "Local time"],
          ["offset", "Local time with its offset (+02:00)"],
          ["utc", "UTC (Z)"],
        ],
      },
      own: (s) => s.log_time_zone ?? "",
      set: (s, v) => ({
        ...s,
        log_time_zone: (v || null) as Settings["log_time_zone"],
      }),
      effective: (e) => e.log_time_zone,
      note:
        "The zone of the time written before each line when Log timestamps is on. " +
        "The start and end times in the log's header and footer always carry their zone.",
    },
    {
      key: "log_header",
      label: "Log header and footer",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.log_header),
      set: (s, v) => ({ ...s, log_header: toFlag(v) }),
      effective: (e) => e.log_header,
      note:
        "Starts each session log with the host, address, protocol, jump hosts, " +
        "device user, your operating system user and computer, the app version and " +
        "the start time, and ends it with the end time and why the session ended. " +
        "Never a password or key. Has no effect while logging is off.",
    },
    {
      key: "log_rotate_daily",
      label: "Log: new file at midnight",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.log_rotate_daily),
      set: (s, v) => ({ ...s, log_rotate_daily: toFlag(v) }),
      effective: (e) => e.log_rotate_daily,
      note:
        "A session that runs past midnight goes on in a new log file, named by the " +
        "log file name template with _part002 after it (on by default). The day is " +
        "the one of the Log time zone. Has no effect while logging is off.",
    },
    {
      key: "log_max_size",
      label: "Log: new file at size (MiB)",
      input: { kind: "number", min: 0, max: MAX_LOG_MAX_SIZE_MIB },
      own: (s) => s.log_max_size?.toString() ?? "",
      set: (s, v) => ({ ...s, log_max_size: toNumber(v) }),
      effective: (e) => e.log_max_size,
      note:
        "A log file that reaches this size goes on in a new one, never cut inside a " +
        "line. 100 unless set; 0 never starts one for its size.",
    },
    {
      key: "log_keep_days",
      label: "Keep logs (days)",
      input: { kind: "number", min: 0, max: MAX_LOG_KEEP_DAYS },
      own: (s) => s.log_keep_days?.toString() ?? "",
      set: (s, v) => ({ ...s, log_keep_days: toNumber(v) }),
      effective: (e) => e.log_keep_days,
      note:
        "When a session log starts, files in the host's log folder last written " +
        "longer ago than this are deleted, but only files the log file name " +
        "template (or the default name) can have made, text and raw logs alike. " +
        "0 keeps all (the default). " +
        "A value deletes nothing until you allow it on this computer.",
    },
    {
      key: "log_raw",
      label: "Raw log",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.log_raw),
      set: (s, v) => ({ ...s, log_raw: toFlag(v) }),
      effective: (e) => e.log_raw,
      note:
        "Also writes everything the device sent, byte for byte, control sequences " +
        "included, to a .raw file beside the text log. It rotates and is deleted " +
        "with it, and holds anything the device shows, passwords included if it " +
        "echoes them. Off by default.",
    },
    {
      key: "log_actions",
      label: "Log what the app did",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.log_actions),
      set: (s, v) => ({ ...s, log_actions: toFlag(v) }),
      effective: (e) => e.log_actions,
      note:
        "Writes a line into the session log when snippet steps run in the session " +
        "and when a paste you confirmed goes out, for example " +
        "'§ --- paste of 12 lines confirmed ---'. Has no effect while logging is off.",
    },
    {
      key: "backup_on_login",
      label: "Back up on login",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.backup_on_login),
      set: (s, v) => ({ ...s, backup_on_login: toFlag(v) }),
      effective: (e) => e.backup_on_login,
      note:
        "Each SSH session saves the configuration in the host's config history once " +
        "connected, over a second channel on the same connection: nothing shows in " +
        "the terminal. A device that refuses a second channel gets a second login " +
        "with the host's stored credential profile, so one that asks a one-time code " +
        "or sends a push at login does so twice. It does not apply to telnet " +
        "or serial hosts, or hosts without a usable platform definition with a " +
        "show-config command. Backups are as sensitive as the configurations themselves.",
    },
    {
      key: "backup_keep_versions",
      label: "Keep backup versions",
      input: { kind: "number", min: 0, max: MAX_BACKUP_KEEP_VERSIONS },
      own: (s) => s.backup_keep_versions?.toString() ?? "",
      set: (s, v) => ({ ...s, backup_keep_versions: toNumber(v) }),
      effective: (e) => e.backup_keep_versions,
      note:
        "The most versions of the host's configuration its config history keeps; " +
        "older ones are deleted after each backup, never the newest. 0 keeps all " +
        "(the default). " +
        "A value deletes nothing until you allow it on this computer.",
    },
    {
      key: "backup_keep_days",
      label: "Keep backup versions (days)",
      input: { kind: "number", min: 0, max: MAX_BACKUP_KEEP_DAYS },
      own: (s) => s.backup_keep_days?.toString() ?? "",
      set: (s, v) => ({ ...s, backup_keep_days: toNumber(v) }),
      effective: (e) => e.backup_keep_days,
      note:
        "Versions replaced by a newer one longer ago than this are deleted " +
        "after each backup, never the newest or the one before it. 0 keeps all " +
        "(the default). With both settings, a " +
        "version goes when either says so. Deleting by age stops, and says " +
        "why, when it would delete more than half the versions at once or the " +
        "newest is older than the days kept. " +
        "A value deletes nothing until you allow it on this computer.",
    },
    {
      key: "environment",
      label: "Environment",
      input: {
        kind: "choice",
        options: [
          ["production", "Production"],
          ["staging", "Staging"],
          ["lab", "Lab"],
        ],
      },
      own: (s) => s.environment ?? "",
      set: (s, v) => ({
        ...s,
        environment: (v || null) as Settings["environment"],
      }),
      effective: (e) => e.environment,
      unset: "none",
      note:
        "Production sessions get a red tab and border, and a paste of more " +
        "than one line always asks first.",
    },
    {
      key: "paste_line_delay",
      label: "Paste line delay (ms)",
      input: { kind: "number", min: 0, max: MAX_PASTE_LINE_DELAY_MS },
      own: (s) => s.paste_line_delay?.toString() ?? "",
      set: (s, v) => ({ ...s, paste_line_delay: toNumber(v) }),
      effective: (e) => e.paste_line_delay,
      note: "A wait between pasted lines, for devices that drop fast input.",
    },
    {
      key: "paste_wait_prompt",
      label: "Paste waits for the prompt (s)",
      input: { kind: "number", min: 0, max: MAX_PASTE_WAIT_PROMPT_SECS },
      own: (s) => s.paste_wait_prompt?.toString() ?? "",
      set: (s, v) => ({ ...s, paste_wait_prompt: toNumber(v) }),
      effective: (e) => e.paste_wait_prompt,
      note:
        "Seconds to wait for the device's prompt after each pasted line " +
        "before giving up and stopping the paste (the line delay is the " +
        "least wait). 0 does not wait for it.",
    },
    {
      key: "backspace",
      label: "Backspace sends",
      input: {
        kind: "choice",
        options: [
          ["delete", "DEL (^?)"],
          ["control-h", "Backspace (^H)"],
        ],
      },
      own: (s) => s.backspace ?? "",
      set: (s, v) => ({
        ...s,
        backspace: (v || null) as Settings["backspace"],
      }),
      effective: (e) => e.backspace,
      note:
        "Some devices, boot loaders and terminal servers want ^H, and show " +
        "^? on the line otherwise. Applies to the next connection.",
    },
    {
      key: "delete_key",
      label: "Delete sends",
      input: {
        kind: "choice",
        options: [
          ["vt220", "Escape sequence (ESC [ 3 ~)"],
          ["delete", "DEL (^?)"],
          ["control-h", "Backspace (^H)"],
        ],
      },
      own: (s) => s.delete_key ?? "",
      set: (s, v) => ({
        ...s,
        delete_key: (v || null) as Settings["delete_key"],
      }),
      effective: (e) => e.delete_key,
      note: "What the Delete key sends. Applies to the next connection.",
    },
    {
      key: "enter_sends",
      label: "Enter sends",
      input: {
        kind: "choice",
        options: [
          ["crlf", "CR LF (telnet's end of line)"],
          ["cr", "CR only"],
        ],
      },
      own: (s) => s.enter_sends ?? "",
      set: (s, v) => ({
        ...s,
        enter_sends: (v || null) as Settings["enter_sends"],
      }),
      effective: (e) => e.enter_sends,
      note:
        "What the Enter key sends over telnet and raw TCP. Unset: CR LF over " +
        "telnet, CR only over raw (what most raw console ports want). " +
        "Applies to the next connection.",
    },
    {
      key: "local_echo",
      label: "Local echo",
      input: {
        kind: "choice",
        options: [
          ["auto", "Automatic"],
          ["on", "On"],
          ["off", "Off"],
        ],
      },
      own: (s) => s.local_echo ?? "",
      set: (s, v) => ({
        ...s,
        local_echo: (v || null) as Settings["local_echo"],
      }),
      effective: (e) => e.local_echo,
      note:
        "Whether the session shows what you type itself, over telnet and raw " +
        "TCP. Automatic: telnet does until the device offers to echo, raw " +
        "never does (the device echoes). Turn it on for a raw port that " +
        "does not echo, off for one that echoes while telnet shows it twice. " +
        "Applies to the next connection.",
    },
    {
      key: "telnet_tls",
      label: "Telnet over TLS",
      input: { kind: "choice", options: ON_OFF },
      own: (s) => flag(s.telnet_tls),
      set: (s, v) => ({ ...s, telnet_tls: toFlag(v) }),
      effective: (e) => e.telnet_tls,
      note:
        "Telnet inside TLS 1.2 or newer, as console servers offer it (port " +
        "992 unless the Port setting says). The device's certificate must " +
        "be for its address and signed by an authority this computer " +
        "trusts, or by the CA file's; a self-signed one is shown with its " +
        "fingerprint for you to trust, and a trusted one that changes is " +
        "refused. Applies to the next connection.",
    },
    {
      key: "tls_ca_file",
      label: "TLS CA file",
      input: { kind: "text" },
      own: (s) => s.tls_ca_file ?? "",
      set: (s, v) => ({ ...s, tls_ca_file: toText(v) }),
      effective: (e) => e.tls_ca_file,
      unset: "the system's authorities",
      note:
        "A PEM file of the certificate authorities that sign the devices' " +
        "certificates, for telnet over TLS: then only they are trusted, " +
        "instead of this computer's. A path relative to the workspace " +
        "folder, or a full one.",
    },
    {
      key: "terminal_type",
      label: "Terminal type",
      input: {
        kind: "choice",
        options: [
          ["xterm-256color", "xterm-256color"],
          ["xterm", "xterm"],
          ["vt100", "vt100"],
          ["ansi", "ansi"],
          ["linux", "linux"],
        ],
      },
      own: (s) => s.terminal_type ?? "",
      set: (s, v) => ({
        ...s,
        terminal_type: (v || null) as Settings["terminal_type"],
      }),
      effective: (e) => e.terminal_type,
      note:
        "What the session announces to the device (TERM). Some older devices " +
        "and console servers draw their menus wrongly with xterm-256color. " +
        "Applies to the next connection.",
    },
  ];

  type Serial = Settings["serial"];
  const serialRow = (
    key: keyof Serial,
    label: string,
    input: Row["input"],
    parse: (value: string) => unknown,
  ): Row => ({
    key: `serial.${key}`,
    label,
    input,
    own: (s) => s.serial[key]?.toString() ?? "",
    set: (s, v) => ({ ...s, serial: { ...s.serial, [key]: parse(v) } }),
    effective: (e) => e.serial[key],
    unset: key === "port" ? "none: choose one to open by serial" : undefined,
  });
  const choices = (...values: string[]): Options =>
    values.map((value) => [value, value]);

  const serial: Row[] = [
    serialRow("port", "Port", { kind: "text", list: "serial-ports" }, toText),
    serialRow(
      "baud_rate",
      "Baud rate",
      { kind: "number", min: 1, max: 4294967295, list: "baud-rates" },
      toNumber,
    ),
    serialRow(
      "data_bits",
      "Data bits",
      { kind: "choice", options: choices("5", "6", "7", "8") },
      toNumber,
    ),
    serialRow(
      "parity",
      "Parity",
      {
        kind: "choice",
        // Kept for files that name them; serial ports refuse to open so.
        options: [
          ["none", "none"],
          ["odd", "odd"],
          ["even", "even"],
          ["mark", "mark (not supported by serial ports)"],
          ["space", "space (not supported by serial ports)"],
        ],
      },
      (v) => v || null,
    ),
    serialRow(
      "stop_bits",
      "Stop bits",
      { kind: "choice", options: choices("1", "2") },
      toNumber,
    ),
    serialRow(
      "flow_control",
      "Flow control",
      { kind: "choice", options: choices("none", "hardware", "software") },
      (v) => v || null,
    ),
  ];

  /** The detected serial ports, offered for the port setting. */
  let ports = $state<SerialPortInfo[]>([]);
  let portsError = $state<string | null>(null);
  async function refreshPorts() {
    try {
      ports = await serialPorts();
      portsError = null;
    } catch (error) {
      portsError = `Cannot list the serial ports: ${error}`;
    }
  }
  // Only the connection part offers the serial ports.
  $effect(() => {
    if (part === "connection") void refreshPorts();
  });

  // What the host's retention asks that is not approved on this computer
  // (#357): asked under its setting until allowed; nothing is deleted
  // meanwhile. Fetched again when what applies changes.
  let asks = $state<RetentionAsk[]>([]);
  let askError = $state<string | null>(null);
  const retentionKey = $derived(
    item.kind === "host" && effective
      ? [
          item.id,
          effective.backup_keep_versions?.value,
          effective.backup_keep_days?.value,
          effective.log_keep_days?.value,
        ].join("|")
      : null,
  );
  async function refreshAsks(host: string) {
    try {
      asks = (await retentionAsks(workspace, host)) ?? [];
      askError = null;
    } catch (error) {
      asks = [];
      askError = String(error);
    }
  }
  $effect(() => {
    // Again when an approval is taken back in Preferences (#211).
    void approvalChanges.count;
    if (retentionKey === null || item.kind !== "host") {
      asks = [];
      return;
    }
    void refreshAsks(item.id);
  });
  async function allow(ask: RetentionAsk) {
    if (item.kind !== "host") return;
    try {
      if (ask.held) {
        await deleteHeldRetention(
          workspace,
          item.id,
          ask.value,
          ask.wouldDelete,
        );
      } else {
        await approveRetention(workspace, item.id, ask.kind, ask.value);
        approvalsChanged();
      }
    } catch (error) {
      askError = String(error);
      return;
    }
    await refreshAsks(item.id);
  }

  // What the organisation's policy decides here (#176): shown locked, with
  // what holds and the core's note, which says it when the workspace says
  // otherwise. What the workspace says stays in its files.
  let heldHere = $state<Held[]>([]);
  $effect(() => {
    // The forwards' own section says what the policy decides of them.
    const decided = (policy.view?.settings ?? []).filter(
      ({ field }) => field !== "forwards",
    );
    if (part !== "connection" || decided.length === 0) {
      heldHere = [];
      return;
    }
    type Field =
      | "legacy_crypto"
      | "logging"
      | "agent_forwarding"
      | "x11_forwarding"
      | "proxy_command";
    const applying = Object.fromEntries(
      decided.map(({ field }) => [
        field,
        settings[field as Field] ?? effective?.[field as Field]?.value ?? null,
      ]),
    );
    let current = true;
    heldSettingsOf(applying).then(
      (held) => {
        if (current) heldHere = held ?? [];
      },
      () => {},
    );
    return () => {
      current = false;
    };
  });
  /** Locked at once, with the general note until the core has said more. */
  function heldAt(key: string): Held | null {
    const held = heldSetting(key);
    return held && (heldHere.find((each) => each.field === key) ?? held);
  }
  /** What is only said beside its control: others who share the workspace may
   * use it, so it can be changed here all the same. */
  const SAID_ONLY = "proxy_command";

  /** The serial line matters when it is the protocol or a port is set. */
  const serialUsed = $derived(
    effective?.protocol.value === "serial" ||
      settings.serial.port != null ||
      effective?.serial.port != null,
  );

  const BAUD_RATES = [
    1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400,
  ];

  /** Why `value` cannot be a setting's value, when that is plain to see. */
  function check(row: Row, value: string): string | null {
    const invalid = row.validate?.(value);
    if (invalid) return invalid;
    if (row.input.kind !== "number" || value.trim() === "") return null;
    const number = Number(value);
    const { min, max } = row.input;
    if (!Number.isInteger(number))
      return `${row.label} must be a whole number.`;
    if (number < min || number > max) {
      return `${row.label} must be between ${min} and ${max}.`;
    }
    return null;
  }

  /**
   * Whether the folder's file sets `row` to something the app cannot read,
   * and what applies is assumed in its place (#514): it comes from the
   * folder itself, which holds no value for it. A host with such a value is
   * not loaded at all.
   */
  function unread(row: Row): boolean {
    const applied = effective ? row.effective(effective) : null;
    return (
      item.kind === "folder" &&
      applied !== null &&
      isOwn(applied.origin, item) &&
      row.own(saved ?? settings) === ""
    );
  }

  /** Where a value of `row` is that keeps connections from being made. */
  const refusing = (row: Row): Origin | null =>
    (effective && row.refuses?.(effective)) ?? null;

  /** Whether `row` is a proxy the item's jump host is reached without. */
  const beside = (row: Row): boolean =>
    row.key !== "jump_host" &&
    item.kind === "host" &&
    jumpHostOf(item.id, effective) !== null;

  /** What an overridden setting starts from: what applies now, unless it is
   * only assumed (choosing that very value must count as a change). */
  function prefill(row: Row): string {
    const applied = effective ? row.effective(effective) : null;
    return applied && !unread(row) ? show(applied.value) : "";
  }

  /** The control of `row`. */
  const controlId = (row: Row) => `${uid}-in-${row.key}`;
  const errorId = (row: Row) => `${uid}-err-${row.key}`;

  /**
   * Saves a setting edited in `control`. A value that is refused stays in
   * the control, with the reason under it; one that is saved shows as the
   * file holds it.
   */
  async function commit(
    row: Row,
    value: string,
    control?: HTMLInputElement | HTMLSelectElement,
  ) {
    const problem = check(row, value);
    if (problem) {
      errors[row.key] = problem;
      overriding[row.key] = true;
      return;
    }
    delete errors[row.key];
    const expected = row.own(row.set(settings, value));
    await onchange((current) => row.set(current, value));
    // Without the host editor's draft, a refused save is shown by the
    // inventory above the tree; this field says it instead.
    if (
      saved === undefined &&
      inventory.editError !== null &&
      row.own(settings) !== expected
    ) {
      errors[row.key] = inventory.editError;
      overriding[row.key] = true;
      inventory.editError = null;
      return;
    }
    if (control)
      control.value =
        row.own(settings) || (overriding[row.key] ? prefill(row) : "");
  }

  /** Shows the input of an inherited setting, to give it a value. */
  async function override(row: Row) {
    overriding[row.key] = true;
    await tick();
    document.getElementById(controlId(row))?.focus();
  }

  /** Back to the inherited value. */
  async function useInherited(row: Row) {
    overriding[row.key] = false;
    delete errors[row.key];
    if (row.own(settings) !== "") await commit(row, "");
  }

  /** Where an inherited value comes from, for its chip. */
  function inheritedFrom(origin: Origin): string {
    if (origin.kind === "default") return "Default";
    if (origin.kind === "host") return "this host";
    return `Inherited from ${origin.path === "" ? "workspace" : origin.path}`;
  }

  let newLinkName = $state("");
  let newLinkUrl = $state("");

  function addLink(event: SubmitEvent) {
    event.preventDefault();
    const link = { name: newLinkName, url: newLinkUrl };
    onchange((current) => ({
      ...current,
      web_links: [
        ...current.web_links.filter((l) => l.name !== link.name.trim()),
        link,
      ],
    })).then(() => {
      if (settings.web_links.some((saved) => saved.name === link.name.trim())) {
        newLinkName = "";
        newLinkUrl = "";
      }
    });
  }

  function changeLink(name: string, url: string) {
    return onchange((current) => ({
      ...current,
      web_links: current.web_links.map((link) =>
        link.name === name ? { ...link, url } : link,
      ),
    }));
  }

  function removeLink(name: string) {
    return onchange((current) => ({
      ...current,
      web_links: current.web_links.filter((link) => link.name !== name),
    }));
  }
</script>

{#snippet settingRow(row: Row)}
  {@const own = row.own(settings)}
  {@const applied = effective ? row.effective(effective) : null}
  {@const refused = refusing(row)}
  {@const edited = saved !== undefined && row.own(saved) !== own}
  {@const error = errors[row.key]}
  {@const held = heldAt(row.key)}
  {@const locked = row.key === SAID_ONLY ? null : held}
  {@const inherits =
    locked === null && own === "" && !overriding[row.key] && !error}
  {@const warning =
    row.warns === true ||
    (row.key === "logging" &&
      heldOr(held, own === "" ? applied?.value === true : own === "on"))}
  {@const describedBy =
    [
      error ? errorId(row) : null,
      row.note && noteShown[row.key] ? `${uid}-note-${row.key}` : null,
      held ? `${uid}-held-${row.key}` : null,
    ]
      .filter(Boolean)
      .join(" ") || undefined}
  <div class="setting" data-setting={row.key}>
    <div class="field">
      <!-- The help button sits beside the label, not on a row of its own. -->
      <span class="label">
        <label for={controlId(row)}>{row.label}</label>
        {#if row.note && !warning}
          <IconButton
            icon={Info}
            size="compact"
            label="About {row.label}"
            aria-expanded={noteShown[row.key] === true}
            aria-controls="{uid}-note-{row.key}"
            onclick={() => (noteShown[row.key] = !noteShown[row.key])}
          />
        {/if}
      </span>
      {#if inherits}
        <span class="row chip-row" data-inherited={row.key}>
          <span class="chip" data-edited={edited || undefined}>
            {#if edited}
              <span class="chip-origin">Inherited</span>
            {:else if !effective}
              <span class="chip-value">…</span>
            {:else if refused}
              <span class="chip-value" data-refuses={row.key}
                >cannot be read</span
              >
              <span class="chip-origin"
                >{isOwn(refused, item)
                  ? "Keeps the hosts below from connecting until it is put right"
                  : beside(row)
                    ? `${inheritedFrom(refused)}: not used behind a jump host`
                    : `${inheritedFrom(refused)}: no connection until it is put right`}</span
              >
            {:else if applied}
              <span class="chip-value">{show(applied.value)}</span>
              <span class="chip-origin"
                >{unread(row)
                  ? "Assumed: the file's value cannot be read"
                  : inheritedFrom(applied.origin)}</span
              >
            {:else}
              <span class="chip-value">{row.unset ?? "not set"}</span>
            {/if}
          </span>
          <Button
            size="compact"
            data-override={row.key}
            aria-label="Override {row.label}"
            onclick={() => override(row)}>Override</Button
          >
        </span>
      {/if}
      <!-- Kept in the page when the setting is inherited (hidden). -->
      <span class="row" hidden={inherits}>
        {#if locked}
          <select
            id={controlId(row)}
            name="setting-{row.key}"
            disabled
            aria-describedby={describedBy}
          >
            <option>{locked.value ? "On" : "Off"}</option>
          </select>
        {:else if row.input.kind === "choice"}
          <select
            id={controlId(row)}
            name="setting-{row.key}"
            value={own || (overriding[row.key] ? prefill(row) : "")}
            aria-invalid={error ? "true" : undefined}
            aria-describedby={describedBy}
            onchange={(event) =>
              commit(row, event.currentTarget.value, event.currentTarget)}
          >
            <option value="">Inherit</option>
            {#each row.input.options as [value, label] (value)}
              <option {value}>{label}</option>
            {/each}
          </select>
        {:else}
          <input
            id={controlId(row)}
            name="setting-{row.key}"
            type={row.input.kind}
            min={row.input.kind === "number" ? row.input.min : undefined}
            max={row.input.kind === "number" ? row.input.max : undefined}
            list={row.input.list}
            spellcheck="false"
            value={own || (overriding[row.key] ? prefill(row) : "")}
            aria-invalid={error ? "true" : undefined}
            aria-describedby={describedBy}
            oninput={() => delete errors[row.key]}
            onkeydown={(event) => {
              // Enter gives an overridden setting the value it shows, even
              // when that is the inherited one (no change to commit).
              if (event.key === "Enter" && own === "") {
                commit(row, event.currentTarget.value, event.currentTarget);
              }
            }}
            onchange={(event) =>
              commit(row, event.currentTarget.value, event.currentTarget)}
          />
        {/if}
        {#if !locked}
          <IconButton
            icon={X}
            label="Clear {row.label}"
            title="Use inherited value"
            onclick={() => useInherited(row)}
          />
        {/if}
      </span>
    </div>
    {#if held}
      <p
        class="note"
        id="{uid}-held-{row.key}"
        data-held={held.setting}
        data-held-overrides={held.overrides || undefined}
      >
        {held.note}
      </p>
    {/if}
    {#if error}
      <p
        class="error"
        id={errorId(row)}
        role="alert"
        data-setting-error={row.key}
      >
        {error}
      </p>
    {/if}
    <span class="meta">
      <!-- Said by the chip and the field; shown only for an unsaved edit. -->
      <span
        class="origin"
        class:visually-hidden={!edited}
        aria-hidden={edited ? undefined : "true"}
        data-origin={row.key}
        data-edited={edited || undefined}
      >
        {#if edited}
          {own === "" ? "Inherits" : show(own)} · not saved yet
        {:else if !effective}
          …
        {:else if applied}
          {show(applied.value)} · {describeOrigin(applied.origin, item)}
        {:else}
          {row.unset ?? "not set"}
        {/if}
      </span>
    </span>
    {#if row.note}
      <!-- Kept in the page when closed (hidden), so it can be found. -->
      <p
        id="{uid}-note-{row.key}"
        class="note"
        class:warn={row.key === "logging" || row.warns === true}
        hidden={!warning && noteShown[row.key] !== true}
        data-setting-note={row.key}
      >
        {held ? (row.noteHeld ?? row.note) : row.note}
      </p>
    {/if}
    {#each asks.filter((ask) => ask.setting === row.key) as ask (`${ask.kind}-${ask.held}`)}
      <div
        class="note warn ask"
        role="alert"
        data-retention-ask={ask.setting}
        data-retention-held={ask.held || undefined}
        data-would-delete={ask.wouldDelete}
      >
        <p>{ask.question}</p>
        {#if askError}
          <p class="error" data-retention-error>{askError}</p>
        {/if}
        {#if ask.held}
          <Button
            size="compact"
            data-retention-delete={ask.setting}
            onclick={() => allow(ask)}
            >Delete {ask.wouldDelete === 1
              ? "it"
              : `these ${ask.wouldDelete}`}</Button
          >
        {:else}
          <Button
            size="compact"
            data-retention-allow={ask.setting}
            onclick={() => allow(ask)}>Allow for this host</Button
          >
        {/if}
      </div>
    {/each}
  </div>
{/snippet}

<!--
  The settings, the ones this item sets first; with `fold`, what it only
  inherits is behind a button.
-->
{#snippet rowsOf(rows: Row[], group: string, fold: boolean)}
  <!-- A retention question (#357) is never folded away. -->
  {@const isSet = (row: Row) =>
    row.own(settings) !== "" ||
    unread(row) ||
    refusing(row) !== null ||
    asks.some((ask) => ask.setting === row.key) ||
    (saved !== undefined && row.own(saved) !== row.own(settings))}
  {@const mine = fold ? rows.filter(isSet) : rows}
  {@const inherited = fold ? rows.filter((row) => !isSet(row)) : []}
  {#each mine as row (row.key)}
    {@render settingRow(row)}
  {/each}
  {#if inherited.length > 0}
    <Button
      size="compact"
      variant="ghost"
      class="fold"
      data-inherited-toggle={group}
      aria-expanded={inheritedShown[group] === true}
      aria-controls="{uid}-{group}"
      onclick={() => (inheritedShown[group] = !inheritedShown[group])}
    >
      {#if inheritedShown[group]}
        <ChevronDown size={14} aria-hidden="true" />
      {:else}
        <ChevronRight size={14} aria-hidden="true" />
      {/if}
      {inheritedShown[group]
        ? "Hide inherited settings"
        : `Show ${inherited.length} inherited ${inherited.length === 1 ? "setting" : "settings"}`}
    </Button>
    <!-- Kept in the page when closed (hidden): each still says what applies. -->
    <div id="{uid}-{group}" class="inherited" hidden={!inheritedShown[group]}>
      {#each inherited as row (row.key)}
        {@render settingRow(row)}
      {/each}
    </div>
  {/if}
{/snippet}

{#if part === "device"}
  {@render rowsOf(device, "device", false)}
  {#if platformMatch}
    <p
      class="platform-match"
      data-platform-match={platformMatch.definition ?? ""}
      class:missing={platformMatch.definition === null}
    >
      {#if platformMatch.definition}
        Platform definition: {platformMatch.definition}
        {#if unverified.has(platformMatch.definition)}
          <span data-platform-unverified>({UNVERIFIED})</span>
        {/if}
      {:else if platformMatch.broken}
        The platform definition {platformMatch.broken} has a pattern that cannot be
        used, so it is not used.
      {:else}
        No platform definition answers to “{platformMatch.platform}”.
      {/if}
      <button
        class="definitions"
        data-open-platforms
        onclick={() => openView("platforms")}>Definitions…</button
      >
    </p>
  {/if}
  <datalist id="platforms">
    {#each platformNames as name (name)}
      <option
        value={name}
        label={unverified.has(name) ? `${name}: ${UNVERIFIED}` : undefined}
      ></option>
    {/each}
  </datalist>
{:else}
  {@render rowsOf(connection, "connection", true)}
  <datalist id="jump-hosts">
    {#each hostIds as id (id)}
      <option value={id}></option>
    {/each}
  </datalist>
  <datalist id="credential-profiles">
    {#each profileNames() as name (name)}
      <option value={name}></option>
    {/each}
  </datalist>
  <datalist id="secret-names">
    {#each profiles.view.secrets as name (name)}
      <option value={name}></option>
    {/each}
  </datalist>

  {#if !serialUsed && !serialAsked}
    <Button
      size="compact"
      variant="ghost"
      class="fold"
      data-serial-add
      onclick={() => (serialAsked = true)}>Set up a serial line</Button
    >
  {/if}
  <!-- Kept in the page when unused (hidden): its settings still say what applies. -->
  <section
    aria-label="Serial line"
    data-serial-line
    hidden={!serialUsed && !serialAsked}
  >
    <h4>
      Serial line
      <Button
        size="compact"
        data-serial-refresh
        title="Look for serial ports again"
        onclick={refreshPorts}>Refresh ports</Button
      >
    </h4>
    {@render rowsOf(serial, "serial", true)}
    {#if portsError}
      <span class="origin" role="alert">{portsError}</span>
    {/if}
    <datalist id="serial-ports">
      {#each ports as port (port.name)}
        <option value={port.name}>{port.description || port.name}</option>
      {/each}
    </datalist>
    <datalist id="baud-rates">
      {#each BAUD_RATES as rate (rate)}
        <option value={rate}></option>
      {/each}
    </datalist>
  </section>

  <section aria-label="Web links">
    <h4>Web links</h4>
    {#each effective?.web_links ?? [] as link (link.value.name)}
      {@const own = isOwn(link.origin, item)}
      <div class="link" data-link={link.value.name}>
        <span class="name">{link.value.name}</span>
        {#if own}
          <span class="row">
            <input
              aria-label="{link.value.name} URL"
              value={link.value.url}
              spellcheck="false"
              onchange={async (event) => {
                const input = event.currentTarget;
                await changeLink(link.value.name, input.value);
                input.value =
                  settings.web_links.find((l) => l.name === link.value.name)
                    ?.url ?? "";
              }}
            />
            <IconButton
              icon={X}
              size="compact"
              label="Remove link {link.value.name}"
              onclick={() => removeLink(link.value.name)}
            />
          </span>
        {:else}
          <span class="url">{link.value.url}</span>
        {/if}
        <span class="origin">{describeOrigin(link.origin, item)}</span>
      </div>
    {/each}
    <form class="row" onsubmit={addLink}>
      <input
        class="link-name"
        name="new-link-name"
        placeholder="Name"
        spellcheck="false"
        bind:value={newLinkName}
      />
      <input
        name="new-link-url"
        placeholder={"https://{{address}}/"}
        title={"http or https; {{address}}, {{name}} and other fields are filled in"}
        spellcheck="false"
        bind:value={newLinkUrl}
      />
      <button
        type="submit"
        disabled={newLinkName.trim() === "" || newLinkUrl.trim() === ""}
        >Add</button
      >
    </form>
  </section>

  <ForwardsSetting {item} {settings} {effective} {onchange} />

  {#if (effective?.buttons ?? []).length > 0}
    <section aria-label="Buttons" data-buttons-setting>
      <h4>Buttons</h4>
      {#each effective?.buttons ?? [] as pin (pin.value)}
        <div class="link" data-button-pin={pin.value}>
          <span class="name">{pin.value}</span>
          <span class="origin">{describeOrigin(pin.origin, item)}</span>
        </div>
      {/each}
      <p class="note">
        Snippets on the button bar under the terminal; set in the workspace
        files under <code>buttons</code>, and for a platform in
        <code>_buttons.yaml</code>.
      </p>
    </section>
  {/if}
{/if}

<style>
  section {
    display: grid;
    gap: var(--space-1-5);
  }

  section[hidden],
  .inherited[hidden],
  .row[hidden],
  .note[hidden] {
    display: none;
  }

  .inherited {
    display: grid;
    gap: var(--space-1-5);
  }

  /* A disclosure, so it reads as something to press: a chevron, in the
     accent colour, lined up with the labels. */
  :global(.btn.ghost.compact.fold) {
    justify-self: start;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    margin-left: calc(-1 * var(--space-1));
    padding: 0 var(--space-1);
    color: var(--accent);
    font-weight: var(--weight-medium);
  }

  .label {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
  }

  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  /* Beside its label, the origin and the note sit under the field. */
  @container host-details (min-width: 560px) {
    .field {
      grid-template-columns: var(--label-col, 180px) minmax(0, 1fr);
      align-items: center;
      column-gap: var(--space-3);
    }

    .meta,
    .note,
    .error {
      margin-left: calc(var(--label-col, 180px) + var(--space-3));
    }

    .link {
      grid-template-columns: var(--label-col, 180px) minmax(0, 1fr);
      column-gap: var(--space-3);
      align-items: center;
    }

    .link .origin {
      grid-column: 2;
    }
  }

  h4 {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: 0 0 var(--space-1-5);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  .setting,
  .link {
    display: grid;
    row-gap: var(--space-0-5);
  }

  .field {
    display: grid;
    /* Rows only: the column gap beside the label is set above. */
    row-gap: var(--space-0-5);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .field > .label > label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  .row input,
  .row select {
    flex: 1;
    width: 100%;
  }

  /* What an inherited setting is, in place of its input: the value, where
     it comes from, and the way to give it a value of its own. */
  .chip-row {
    min-height: var(--control-height);
  }

  .chip {
    display: inline-flex;
    flex: 1;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--space-2);
    min-width: 0;
    padding: var(--space-1) var(--space-2);
    background: var(--surface-raised);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .chip-value {
    color: var(--text);
  }

  .chip-origin {
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  input[aria-invalid="true"],
  select[aria-invalid="true"] {
    border-color: var(--danger);
  }

  .origin {
    font-size: var(--text-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  /* Help under a setting; the warning colour is kept for the one note
     that warns (logs can hold secrets). */
  .note {
    margin: var(--space-0-5) 0 0;
    padding: var(--space-1) var(--space-1-5);
    border-left: 2px solid var(--border-strong);
    font-size: var(--text-xs);
    line-height: 1.5;
    color: var(--muted);
  }

  .note.warn {
    border-left-color: var(--warning);
    color: var(--text);
  }

  .note.ask {
    display: grid;
    gap: var(--space-1);
    justify-items: start;
  }

  .note.ask p {
    margin: 0;
  }

  .platform-match {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-0-5) var(--space-2);
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .platform-match.missing {
    color: var(--warning);
  }

  .definitions {
    min-height: 0;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font-size: var(--text-xs);
  }

  .link .name {
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .url {
    overflow-wrap: anywhere;
  }

  .row .link-name {
    flex: 0 1 35%;
  }
</style>
