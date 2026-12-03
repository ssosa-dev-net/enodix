# Terminal

What happens inside a terminal: preferences, rendering, highlighting, snippets, paste safety, input origins and multi-send.

- A closed session in its terminal (#15, #116, #130; `TerminalSession`).
  The scrollback stays; Enter (typed while closed, nothing else reaches
  the shell) or the menu's Reconnect writes `--- reconnecting ---` and
  calls `Session.reconnect(size)`: a host's session connects with the
  host's settings and credential profile of now (the rule is the core's,
  `sessions.md`). The core's note, when the login is not the one the
  session had (a profile it has now, or why the login is asked), is
  written dim on the next line (`noteReconnect`); a refused reconnect
  (host gone, no address, another protocol now) puts its reason and
  advice in the ended bar, which always ends "Press Enter to reconnect."
  (the words "try again with the same settings" of #116 are gone). The
  size is sent again once the command answers if the terminal changed
  meanwhile (09fbfc2). The same component runs in split panes and in
  session windows, so all behave alike.

- When a terminal takes the keys (#141, `src/lib/keys.ts`; the window's
  side and the failure found are in `window.md`, "Who gives a terminal the
  keys later"). `TerminalSession`'s focus effect (its pane made active, a
  window's `focusRequest`, a card or the search bar gone) and the session
  opening focus through `giveKeys`: only if the window asked for the keys
  and nothing moved the keyboard since (a click, a focus on another
  element). So keys typed in another pane while a layout answer or a
  login was on its way stay in that pane. A focus at the instant of a
  click or key on the terminal itself stays a direct `xterm.focus()`:
  answers to the host key, login (and its Cancel, which now focuses
  directly instead of through the effect), paste and search questions,
  the menu closing, notices dismissed. The `[role=dialog]` check is kept.

- The SSH login banner in the terminal (#134; the core's side is in
  `sessions.md`). It arrives as output before `Connected`, so the
  terminal writes it like any output (it is logged and acknowledged the
  same way); a jump host's has a dim line naming it. `TerminalSession`
  sets `bannerShown` when output comes while the state is `connecting`
  (reset on reconnect, written under `--- reconnecting ---`). With it,
  `LoginQuestions` (prop `banner`) sits at the bottom of the pane with no
  backdrop and lets the wheel through to the terminal (the overlay has
  `pointer-events: none`, the card `auto`), and says "The login banner
  is in the terminal above." (`[data-login-banner-above]`); the SSH
  agent's password-fallback card does the same (`.overlay.below-banner`).
  The host-key card stays centred: a device's key is asked before its
  banner can come (only a jump host's banner can be behind it). The Files
  tab's login card has no banner (file connections drop it). Known
  limits: the output and the questions come on different Tauri channels,
  so a large banner may be written just after the card appears (the card
  then moves down); a banner taller than the pane is read by scrolling
  the terminal behind the card.

- Hidden terminals and WebGL (`TerminalSession`, `src/lib/renderer.ts`).
  A hidden terminal is written to like a shown one (#102): xterm.js parses
  its output without drawing it (its render service pauses off screen; the
  WebGL addon is gone) and `consumed` (the acknowledgement) runs from
  `terminal.write`'s callback, once parsed. So a session in a background
  tab keeps being read and logged for as long as it runs, the scrollback
  bounds the memory, a device's queries are answered at once, and the
  modes, alternate screen and colours are right when the tab is shown.
  `reveal` fits the pane only after what was written so far is parsed
  (`catchingUp`), as that output was sent for the size the terminal had.
  The keyword highlighter is paused while hidden (`setVisible(false)` from
  `conceal`; `terminal.onScroll` fires for output parsed out of sight, and
  each pass asks the core): no `highlightLines` while hidden, one pass on
  `reveal` (`TerminalSession.test.ts`, "a tab that is not shown").
  Not measured: the cost of many busy hidden tabs (parsing is on the page's
  main thread). To measure: `npm run measure:hidden` with N hidden tabs each
  flooding, and read `LongestFrameMs` of the shown tab.
  Until #102 hidden output was held in the page, acknowledged at once up to
  1 MiB and then not at all, so the device stopped after about 1.25 MiB
  and with it the log, keepalives and forwards. Why this and not a ring of
  raw bytes in the core acknowledging for the terminal: a ring cut at an
  arbitrary point breaks escape sequences and loses the alternate screen
  and modes, and fixing that means a terminal emulator in the core;
  xterm.js already is one, and parsing without drawing is cheap. The
  bell is still read from the raw bytes (`BellScanner`). Tests: vitest
  `a tab that is not shown` in `TerminalSession.test.ts`; core
  `session_logging.rs`
  `a_session_whose_output_is_only_parked_is_read_and_logged_to_the_end`;
  smoke `tabsAndPanes` (over 3 MiB, `later-lines` in the scripted shell; the command is logged without a prompt, as `later` before it leaves none).
  `webglRenderer(terminal)`: WebGL addon only while shown, at most 8 at
  once (others DOM renderer, queued for a freed context); a hidden
  terminal's context is released with `WEBGL_lose_context` (the addon's
  `dispose` leaves it to GC, which piled contexts past Chromium's 16); a
  lost context retries after 1 s, max 3 losses per showing. The WebGL
  renderer draws no DOM text, so `.xterm-rows` is gone: the smoke reads
  the screen from the buffer through `.terminal`'s `xterm` property
  (`screenOf`), and the WebGL canvas is `.xterm-screen
canvas:not(.xterm-link-layer)` (the link layer is a 2D canvas). Smoke
  `click(label)` only clicks visible buttons. The addon's canvases carry
  inline z-indexes (the link layer's is 2), so `.terminal` has
  `isolation: isolate`: without it they lay over the questions drawn over
  the terminal (host key, login, the failure cards), which have none, and
  took their clicks. The smoke's `decideHostKey` clicks with the mouse
  through `mouseClick`, and `reachable(evaluate, selector)` fails when
  `elementFromPoint` at a control's centre is something else (also the
  login question and the negotiation failure card). The scripted shell has
  `later <s> <text>` (output after a delay) for the hidden-tab check,
  and `later-lines <s> <n>` (`lines <n>` after a delay) for the 3 MiB one.
- Key bindings (#24). Core: `Preferences.shortcuts` (action id → chord,
  only moved ones; ids and defaults in `SHORTCUT_ACTIONS`, in priority
  order) and `snippet_keys` (chord → snippet name); `normalize_chord` is the
  one written form (`Ctrl+Alt+Shift+Key`, Ctrl or Alt required except F1–F24;
  keys: letters, digits, some punctuation, F-keys, Tab, PageUp/Down, Home,
  End, Insert, Delete, Space). `normalized` drops unknown actions, bad
  chords, a second action on a taken chord, and snippet keys on a chord an
  app action uses; `effective_shortcuts()`. Interface: `keyBindings.ts`
  (`chordsOf(event)`: the printed key, `event.key`, first, then the position,
  `event.code`; `bindingOf` takes the first chord bound to an action or a
  snippet and stops at a reserved printed chord, so the printed letter wins
  and copy/paste stay where the user sees them; `chordOf` is the first, what
  Preferences records; `typedLetter` is the letter match shared by the
  terminal's copy, paste and search keys and the app's fixed keys: printed
  Latin letter, else position), `App.svelte` `shortcut()` dispatches the nine
  movable actions by `bindingOf`, then snippet keys (only with a connected
  active session, via `sendSnippet`; `event.repeat` sends nothing and is
  swallowed), then the fixed keys (tab cycling, side views). Reserved keys:
  core `RESERVED_KEYS`/`reserved_key` (copy, paste, search, tab keys, zoom,
  side views); `normalized` drops a shortcut or snippet key on one on read and
  write; the shell serves the list as `reserved_keys`, the interface keeps it
  in `reservedKeys` and the Preferences view refuses to record one and says
  why (`[data-key-refused]`). Checked by a throwaway script over key events
  for QWERTY, AZERTY, Dvorak and Cyrillic (no interface test runner).
  Preferences view `[data-key-bindings]` (`preference-key-<action>`,
  `preference-new-snippet-key`). Limits: tooltips/palette hints and
  `SessionWindow.svelte` still use the default keys; zoom and the terminal's
  copy/paste keys are not movable. Smoke: `screensOf080` (Quick open moved
  to Ctrl+Alt+J opens the palette there and no longer on Ctrl+K,
  Ctrl+Shift+F refused with its reason in `[data-key-refused]`, a snippet
  key sending a one-line snippet once; all reset after).
- Colour schemes (#24). `Preferences.color_scheme` (`ColorScheme`:
  default, solarized-dark, solarized-light, dracula, nord, gruvbox-dark;
  kebab-case in the file) and `custom_colors` (name → `#rrggbb` over the
  scheme, names in `COLOR_NAMES`: background, foreground, cursor,
  selection and the 16 ANSI names as highlight rules spell them;
  `normalized` drops unknown names and bad colours, `#rgb` expands). The
  core only keeps the choice; the palettes are `src/lib/colorSchemes.ts`
  (`SCHEME_THEMES`) and `terminalTheme(dark)` layers scheme → own colours,
  `default` being the old `DARK_TERMINAL`/`LIGHT_TERMINAL`. `highlightColor`
  resolves palette names through `terminalTheme`, so rules follow the scheme;
  the highlighter's cache key includes `paletteKey()` so rows redraw when
  the scheme or an own colour changes. Preferences view: `preference-color-
  scheme`, `[data-own-colors]` with `preference-color-<name>` inputs.
  Smoke: `screensOf080` (Dracula sets the terminal's xterm theme
  background to `#282a36`, the contrast check passes, then back to
  default). Own colours are not driven by the smoke.
- Terminal comforts (#19, `src/preferences.rs`). `Preferences { theme:
System|Light|Dark, font_family, font_size (8–36, default 14),
scrollback (0–100,000, default 10,000), copy_on_select,
right_click_paste }` in `<data folder>/preferences.yaml` (snake_case
  keys; camelCase over IPC). `load` is forgiving per key (bad value →
  that default; out of range → clamped); `save` normalises; `zoom(FontZoom::
In|Out|Reset)`. A separate file from `state.yaml` because
  `workspace_open` rewrites `AppState` whole. Shell: `UserPreferences`
  (Mutex), `preferences_get` / `preferences_save` / `preferences_zoom`
  (each returns what was saved; the window frame gets `set_theme`, and
  the saved theme at build). Interface: `preferences.svelte.ts` (requests
  queued in order; `isDark()` = preference or `prefers-color-scheme`,
  live), `App.svelte` sets `<html data-theme=light|dark>` (`app.css`
  light tokens override the dark base), `PreferencesView.svelte`, a view
  tab since #68 (`[data-view=preferences]`, opened by the
  `[data-open-preferences]` gear at the foot of the activity rail or
  Ctrl+,; fields
  `preference-theme|font-family|font-size|scrollback|copy-on-select|
right-click-paste`, saved on `change`). Zoom: Ctrl+= / Ctrl+- / Ctrl+0
  (`zoomShortcut`, works with dialogs open) and Ctrl+scroll over a
  terminal; all terminals share the size. `TerminalSession` keys
  (`attachCustomKeyEventHandler`): Ctrl+Shift+C / Ctrl+Insert copy,
  Ctrl+C copies only with a selection (else ^C goes out), Ctrl+V /
  Ctrl+Shift+V / Shift+Insert paste (so ^V no longer reaches devices,
  as in Windows Terminal), Ctrl+Shift+6 and Ctrl+ the key that prints `^`
  send 0x1E through `terminal.input(..., true)` (#99: xterm.js sends nothing
  for Ctrl+Shift+digit; plain Ctrl+6 is xterm.js's; one press sends one
  byte, repeats are taken and send nothing; the app's shortcuts run first,
  so a user's binding on the chord wins; typed origin, so it reaches the
  group), Ctrl+Shift+A / Ctrl+Shift+K / Ctrl+Shift+X select all, clear the
  scrollback and save it as text (#105: `xterm.selectAll()`, `xterm.clear()`
  (the core's session log is fed from the raw output, so it is untouched),
  and `scrollbackText` in `src/lib/scrollbackText.ts`, which joins rows with
  `isWrapped`; `saveScrollbackText` in `src/lib/scrollback.ts` asks with the
  dialog plugin's `save` and calls the shell command `scrollback_save`, which
  is the core's `scrollback::save_text`; also session menu entries
  `[data-select-all]`, `[data-clear-scrollback]`, `[data-save-scrollback]`;
  the three keys are in `RESERVED_KEYS`; a failed save is a dim line on the
  terminal; tests in `scrollbackText.test.ts`, the "scrollback actions"
  block of `TerminalSession.test.ts` and `crates/core/tests/scrollback.rs`;
  the smoke test checks select all and clear and that the menu offers save,
  not the native dialog), Ctrl+Shift+F opens the search bar
  (`[data-terminal-search]`, `[data-search-results]` "n of m",
  `[data-search=previous|next|close]`, Enter / Shift+Enter, Escape from
  any of the bar's controls (the form's keydown; the arrows keep the keys
  in the field, #94);
  `@xterm/addon-search`, needs `allowProposedApi`). **Every paste goes
  through `pasteText`** (keys, right click, the browser's own paste
  event) and every snippet with text (#22; a snippet with steps is run by
  the core instead, see Snippet steps): hook paste safety (multi-line
  confirmation) there. The
  clipboard is `navigator.clipboard` (WebView2 allows reading it; no
  plugin). Copy-on-select copies on the left button's release (a
  window `mouseup` after a press in the terminal); copying 150 ms later from
  `onSelectionChange` failed in the smoke (cause not established). Smoke: `terminalComforts` (emulates
  `prefers-color-scheme`, uses the real clipboard through PowerShell and
  restores it), then restarts the app and checks the dialog's values.
- Keyword highlighting (#21, `src/highlight.rs`, `src/workspace/highlights.rs`).
  Decoration only: the core matches **screen text**, never session bytes
  (output pipeline, flow control and logs are untouched). `Highlighter::
spans(line)` → `Span { start, end (chars, i.e. code points), color, rule }`,
  non-overlapping, earlier rule wins; `Highlighter::default()` = the 6
  `BUILT_IN_RULES` (`state-down|warning|up`, `ipv4`, `ipv6`, `interface`;
  the IP ones match loose candidates then validate with `std::net` +
  neighbour checks, only while the pattern is the built-in one). Colours:
  `#rrggbb` or `COLOR_NAMES` (`red`, `bright-cyan`, ...: the terminal
  theme's palette, resolved by `highlightColor` in the interface).
  `_highlights.yaml` at the root: name → `pattern`, `color`, `enabled`;
  a built-in name changes that rule (any subset of keys). Order: workspace
  rules (file order), then built-ins. `Workspace::highlight_rules()` →
  `ListedRule { rule, source: BuiltIn|Changed|Workspace, error }` (a bad
  regex stays listed with `error`, is a `Problem`, highlights nothing);
  structurally bad entries are `Problem`s and left out.
  `save_highlight_rule(previous, rule)` (built-ins: only differences are
  written, none → entry removed; an off rule may keep a broken pattern),
  `delete_highlight_rule` (resets a changed built-in). Global switch:
  `Preferences.highlighting` (per user). Shell: `highlight_lines(lines)`
  (open workspace's highlighter, else built-ins), `highlight_built_in_rules`,
  `highlight_rule_save/delete`; `WorkspaceView.highlight_rules`. Interface:
  `highlight.svelte.ts` `highlightTerminal(terminal)` sends the visible
  rows (wrapped rows joined, at most `WRAP_MARGIN` rows off screen) once
  per frame after `onRender`, caches answers by text, draws xterm
  decorations (`foregroundColor`, one marker per row), redraws a row only
  when its text/rules/theme change, clears on buffer switch; smoke reads
  `.terminal`'s `highlights.shown()`. `HighlightRules.svelte`, a view
  tab since #72 (view `highlights`, one tab, no subject, also without a
  workspace: `[data-view=highlights]`, opened by `[data-open-highlights]`
  in the Preferences view or the palette's
  `[data-palette-command=highlights]`; Escape leaves the form only;
  rows `[data-highlight-rule]`/`[data-highlight-source]`,
  `[data-rule-error]`, `[data-rule=new|edit|delete|reset|save|close]`;
  Close closes the tab). Smoke `highlighting` splits it below the
  session and checks rules there (`sessionSlot`, not `SHOWN_SESSION`,
  as the rules' pane may be active). Known
  limits: per-rule switches live in the shared workspace file (no per-user
  per-rule switch); highlights colour over device-set colours; built-in
  `error` does not match `errors` (counter lines would all go red).
- Snippets and templating (#22, `src/template.rs`, `src/workspace/snippets.rs`).
  `Template::parse(text)`: variables `{{name}}` (trimmed, matched ignoring
  case; a `{{` that makes no valid name stays literal; no escape syntax);
  `variables()`, `fill(&Variables)` → text or `MissingVariables { names }`
  (values inserted as-is, never re-expanded). `Variables` = name → value,
  ignoring case; `fill_gaps(other)`. `ResolvedHost::variables()`: `name`,
  `address`, built-in fields by file key, `role` (id), `tags` (effective,
  `", "`-joined), custom fields as `custom.<key>` and bare `<key>` (unless a
  built-in has that name); blank fields are left out (so asked for).
  `WebLink::fill(&Variables)` uses the same templating (see #24 below).
  `_snippets.yaml` at the root: name → text, or → `{ group, text }`;
  `Workspace::snippets/snippet/find_snippets(query)/save_snippet(previous,
&Snippet)/delete_snippet`; never writes over a badly defined entry of the
  same name. `Snippet::expand(&Variables)` → lines (split at CRLF/LF/CR, a
  final break ends the last line). `Workspace::expand_snippet(name,
Option<&HostId>, answers)`: host values first, answers fill the gaps (an
  empty answer counts), else `ExpandError::Missing`. Shell: `snippet_find`,
  `snippet_save`, `snippet_delete`, `snippet_expand` (→ `{kind: lines}` or
  `{kind: missing, names}`); `WorkspaceView.snippets`. Interface:
  `SnippetsView.svelte`, the Snippets side view (#65; `[data-snippets]`:
  header with `[data-snippet-new]`; no snippets → `[data-snippets-empty]`
  one sentence + `[data-snippet-first]`; else filter
  `input[name=snippet-filter]` (`snippets.query`, kept across views;
  matched by the core's `snippet_find`, as the palette, shown in file
  order by group), `[data-snippet-target=<session name or "">]`,
  `[data-snippets-none]`, groups `[data-snippet-group=<group or "">]`,
  rows `[data-snippet=name]` send (with `[data-snippet-preview]`, the
  first line), `[data-snippet-edit|delete]`; `[data-mode=list|edit]`:
  new/edit show `SnippetForm.svelte` in the view in place of the list,
  as the Credentials view's forms (#79; `form[data-snippet-form]
[data-snippet-editing=<previous name or "">]`, fields
  `snippet-name|group|text`, `[data-snippet-save|cancel]`,
  `[data-snippet-error]`; Escape or Cancel back to the list; the form is
  the view's own state, so leaving the view drops it)),
  `SnippetVariables.svelte` (pane-scoped since #79: drawn inside the
  target session's `.slot`, as the paste confirmation, not `aria-modal`,
  Escape handled on itself; `[data-snippet-variables=<snippet>]`, inputs
  `variable-<i>` with `data-variable`, `[data-snippet-variables-send|
cancel]`; hiding or closing its tab drops it, and shortcuts stay on
  while it is open); palette: a query starting with `>` searches snippets
  (`[data-snippet-hit]`), Enter sends. `sendSnippet` in `App.svelte` sends
  to the active pane's connected session via `TerminalSession`'s exported
  `sendText` (`bind:this` into `terminals`), which calls **`pasteText`**:
  text snippets and clipboard pastes share it, and it sends line by line (one
  `terminal.paste` per line, line break included); #23 hooked paste
  safety there (see below). Known limit: with bracketed paste on (bash 5.1+), each line arrives as
  pasted text, so the shell inserts rather than runs it (as for any
  paste). Svelte gotcha: a `{@const}` destructured from state re-derives,
  so read it before clearing that state in a handler.
- Button bar (#107, `workspace/buttons.rs`, `ButtonBar.svelte`). Pins are
  snippet names, never text: `Settings.buttons` (key `buttons`, one name or
  a list; host files and `_folder.yaml`, inherited) and `_buttons.yaml`
  (platform name -> names; `BUTTONS_FILE`, a root file, in `kind.rs`
  `ROOT_FILES`, compared in `refresh`). `Workspace::host_buttons(id)` ->
  `[HostButton { pin, source: host|folder{path}|platform{name}, snippet:
  Option<ButtonSnippet { name, first_line, steps }>, problem }]`: host, then
  folders nearest first (`EffectiveSettings.buttons`), then the platform
  (list key equal ignoring case, or a name or other name of the same
  definition), each name once ignoring case; a pin naming no snippet stays
  with `problem` set. Shell: `snippet_buttons {host}`, `session_buttons {id}`
  (as `session_snippet_expand`). Interface: **no send path of its own**: a
  click calls the window's `sendSnippet(name)` that a key-bound snippet
  calls (`App.svelte`: active connected tab; `SessionWindow.svelte`: its
  active tab), so text goes through `pasteText`, steps through `runSteps`
  and its gates, the group through `pasteEach`, production asks as for a key.
  Markers: `[data-button-bar=<n>]` (role toolbar), `[data-button=<pin>]`
  (`aria-disabled` when no snippet; title = problem, first line or "N
  steps"; `data-button-steps`, `data-button-source`), `[data-button-bar-hide]`,
  folded `[data-button-bar-folded] [data-button-bar-show]`. Hidden is per
  window: the main window's is the preference `button_bar_hidden`; a
  session window keeps it in memory (its label is numbered per run). The
  bar takes `hidden`/`onhidden`/`onkeys` props. Buttons `preventDefault`
  on mousedown (keys stay in the terminal, as `keepKeys` in PaneView) and
  after every send (any path) `onkeys` gives the keys back unless a
  variables dialog is open. The bar reloads on `workspace-changed`, on
  window focus (an in-app edit from another window sends no event) and on
  `inventory.workspace.revision`. The bar sits over the
  status line across the whole window (not inside the panes, whose rects
  `PaneRects` measures). Limits: pins are edited in the files (the Settings
  panel lists them read-only, as forwards); a platform's list is not in the
  platform definition, so it is not part of its digest. Tests:
  `tests/button_bar.rs`, `ButtonBar.test.ts`. Smoke: in `snippets`.
- Environment marking and paste safety (#23, `src/paste.rs`).
  `PasteSafety { environment, line_delay_ms }` (camelCase over IPC;
  `Default` = quick connect) = `ResolvedHost::paste_safety()`;
  `Workspace::host_paste_safety()` gives every host's (shell:
  `WorkspaceView.host_safety`, interface `hostSafety(id)`). Inherited
  setting `paste_line_delay` (ms, 0–`MAX_PASTE_LINE_DELAY_MS` 10,000,
  default 0). `plan_paste(text, &safety, PasteRules)` →
  `PastePlan { lines, confirm, line_delay_ms, shown, controls,
  marker_removed }`: lines split after CRLF/LF/lone CR (breaks kept).
  `confirm` (#113, #114) = control characters (C0 but tab and breaks, DEL,
  C1, zero-width and format characters U+200B-200F, U+2060-2064, U+FEFF,
  U+061C, the bidirectional controls U+202A-202E and U+2066-206F, and a
  lone CR, one not followed by LF; shown as `^X`, `\u{..}` and `^M` plus a
  line break) on any host, or a line break anywhere on production (whatever the
  preferences), or more than one line with `confirm_multi_line`, or a line
  break with `confirm_line_break`. A line with no break never asks. The
  bracketed-paste end marker (`ESC [ 201 ~`, and `CSI 201 ~` 8-bit) is
  removed, repeatedly so removing one cannot join another, and sets
  `marker_removed` (it holds ESC, so the paste asks); `shown` is the
  text the card shows (`^[`, `^H`, `^?`; a C1 as `\u{9b}`), which the
  interface must use, never the raw text (the card, the group card and the
  tests: `groupPaste.test.ts` fails if the group card shows `lines.join`
  again). The interface tests' fake `paste_plan` answers only from
  `src/test/paste-plans.json`, which the Rust test
  `paste_plan_fixtures.rs` keeps equal to what the core plans (rewrite it
  with `UPDATE_PASTE_PLANS=1 cargo test -p enodix-core --test
  paste_plan_fixtures` after changing the rule or its cases). Known limit
  (before #113): a very long line or many lines can push the risky part
  out of view in the card while Paste stays clickable. `PasteRules` (`Preferences::
  paste_rules()`): `Preferences.confirm_multi_line_paste` (default true,
  `preference-confirm-multi-line-paste`) and `confirm_line_break_paste`
  (default **false**, today's rule for one line kept;
  `preference-confirm-line-break-paste`). `plan_group_paste(members,
  rules)`: any member's own plan asks, or, with more than one member,
  `confirm_multi_line` and a line break in any member's plan (most
  imported hosts are not marked). `PasteConfirm` shows
  `[data-paste-controls]` when `controls`. Since #116 the core enforces
  it (`src/paste/gate.rs`): shell `paste_plan { id, text }` (the window's
  `safety` is sent but not read) plans with a `SessionNow { safety:
SessionRecords::paste_safety(id, workspace), connection:
SessionManager::connection(id) }` (a number each open and reconnect
  gets) through `PasteGate::plan` → `GatedPastePlan` (the plan + `token`,
  64 hex); `paste_plan_group { tab, members: [{ session, text }] }` plans
  for the group's members and revision as the core has them
  (`Windows::group_paste_members` for the calling window's tab), each
  with the text the window gives it; a member it gives none gets nothing
  but still counts for the question (with the others' text) →
  `GatedGroupPastePlan`; `paste_approve { token }` after the user's yes
  (a plan that does not ask is approved at once; `false` for a token the
  core no longer has: the terminal says it was not sent),
  `paste_forget { token }` on Cancel; `group_paste_send` carries the
  token to each member's window (`GroupPasteLines.token`).
  `session_input { .., token }`: origin `pasted` / `group-paste` goes out
  only if `PasteGate::pasted(token, session, data, group revision now,
  SessionNow now)` takes it: the token known (`PASTE_TOKEN_LIFETIME` 30
  min; spent once every line went out), approved, for that session, the
  same kind (alone or group), the group revision unchanged, the session's
  safety and connection what they were at the plan (else
  `SessionChanged` and the token is gone), and `data` the session's next
  planned line as xterm.js pastes it (`sent_as_pasted`: `\r\n` and `\n` as
  `\r`, bare or inside `ESC[200~` … `ESC[201~`), compared once both are
  in the session's encoding (`sent_as_pasted_in`, the bytes that go
  out). That encoding is the open session's, not the host's in the
  workspace now: `SessionNow::of(manager, records, session, workspace)`
  takes the environment and line delay from `SessionRecords::paste_safety`
  and the encoding from `SessionManager::encoding` (what the latest
  connection writes in: its options' encoding, UTF-8 for a local session,
  the system's ssh client included, and for a second channel), so a host
  edited while its session is open plans in the encoding the device still
  gets (second review of #215). A plan with `unencodable` characters (any member's, for a group)
  is never approved (`approve` answers `false`), so none of its lines
  goes out whatever the window does; a character that becomes a C1
  control byte once encoded (`›` is 0x9B in windows-1252) sets
  `controls` and asks (#112 with #116); else nothing of it is
  sent, and the shell emits `paste-refused { id, reason }`, which the
  session's terminal shows as a dim "not sent" line. Every other origin,
  and `session_write`, must pass `is_typing` (#187): at most
  `MAX_TYPED_BYTES` (1024), and a line break (CR, LF, keypad Enter
  `ESC O M`, NEL `U+0085`) only alone or after Escape. A mouse report
  (origin `mouse`, and `session_write`) may instead be old-style X10
  reports (`is_mouse_report`: `ESC [ M` and three bytes from `0x20`),
  whose column and row bytes can read as NEL (column 162, row 101 is
  `0xC2 0x85`). Known limit, what
  typing is assumed to be: the core cannot tell typing from a paste a
  window types a line and Enter at a time, and the yes is the window's
  `paste_approve`, so the gate holds against a faulty window, not a
  compromised one (`docs/trust.md`). Tests: `tests/paste_session_encoding.rs`
  (`SessionNow::of` with real sessions: a host edited while open, the
  digest, a second channel, a local session), `tests/paste_gate.rs` (with
  the review's attacks: replay, threads, other text, a host turned
  production, a reconnect, a member left out), `src-tauri/src/tests/
paste.rs` (no token, a made-up one, a spent one; production asks
  whatever the window claims; Cancel; a host turned production; a
  reconnect; another session's token; a host's encoding edited while its
  session is open, and a digest in the session's encoding (the second
  review); a local session to a windows-1252 host plans in UTF-8; an X10
  mouse report that reads as NEL is sent; typed, mouse, long typed, reply and
  `session_write` lines). The shell harness's `type_text` sends a key at
  a time. Interface: `pasteText` in `TerminalSession`
  queues pastes, plans, shows `PasteConfirm.svelte`
  (`[data-paste-confirm=production|staging|lab|none]`, `[data-paste-lines=n]`,
  `[data-paste-text]`, `[data-paste=cancel|send]`; Cancel focused on
  production), then sends line by line with the delay inside the loop,
  stopping if the session closes. Colours: `--env-*` tokens in `app.css`;
  tabs `[data-environment]` (+ `[data-tab-production]` "PROD"), the
  session `.session[data-environment]` border (3px production, 1px
  others) and `[data-environment-badge]`. Since #84 the app keeps each
  session's record (`session::SessionRecord`, `SessionRecords` in the
  shell): name and title (from the interface, `session_open { name,
  title }`), and from the workspace at open time the host id, its
  workspace root, the address (when the title lacks it), the jump host
  (SSH only, not itself), the paste safety and the role
  (`SessionRecord::for_host`; quick connections `SessionRecord::new`). A
  duplicate copies it, `session_discard` forgets it; `session_open` and
  `session_duplicate` return it, `session_record { id }` reads it. A
  session window and a session arriving in the main window show the
  record (the main window then prefers the live host's safety and role,
  as before, while the host is in the open workspace). Since #116 the core
  plans with its own record of the session's host (`paste_safety`), not
  the safety the window sends. Smoke: `pasteSafety`. Since #86
  snippets from the main window go to the terminal used last, whichever
  window it is in, and a session window fills and asks for them itself
  (`window.md`).
- A paste in flight (#115, `crates/core/src/paste/wait.rs`, `src-tauri/src/paste_wait.rs`,
  `pasteEach` in `TerminalSession`). Setting `paste_wait_prompt` (seconds,
  0 off, max `MAX_PASTE_WAIT_PROMPT_SECS` 3,600, inherited; keys in
  `HOST_KEY_ORDER`/`FOLDER_KEY_ORDER`, `ExportedSettings`, the Settings
  panel) -> `PasteSafety.wait_prompt_secs` (`#[serde(default)]`; part of what
  the gate compares) -> `PastePlan.wait_prompt_secs` (camelCase
  `waitPromptSecs`; the interface fixture is regenerated with
  `UPDATE_PASTE_PLANS=1`). Behaviour is the core's: `PasteWaits` (one per
  session, cheap to clone) `begin(manager, session, prompt)` takes an
  `OutputWatch` before the first line, `after_line(session, line, least,
  timeout) -> LineWait::{Ready, TimedOut{line, seconds, message}, Cancelled,
  SessionEnded}` waits for the prompt as the steps engine does (it shares
  `steps::prompt_end` and `Screen`: the platform's prompt else
  `DEFAULT_PROMPT`, at the end of the current line, output since the last
  line, quiet `PROMPT_SETTLE`), never before `least` (the line delay) and
  never past `timeout` (at least `least`); `end(session)` drops the watch and
  ends a wait (`Cancelled`). `OutputWatch::take_now` drains what is already
  there. Shell: `paste_wait_begin {id}` (false when the host's setting is 0;
  prompt from `host_platform(..).prompt`), `paste_wait_line {id, line, text}` (`text`: the line sent, whose echo is not
  taken for the prompt: `Screen::echoes`/`at_prompt`)
  (least and timeout from the session's own record, not the window),
  `paste_wait_end {id}`; `PasteWaits` is managed. Interface: a paste of
  more than one line sets `pasteRun` and shows the bar
  `[data-paste-run][data-paste-sent][data-paste-total][data-paste-waiting]`
  (named by the first line of the core's `shown`, with `[data-paste-stop]`
  and the hint "Typing stops it"); stopping (the button, or a `typed` key in
  the input callback, which is not sent) is read between lines and cuts the
  delay or the core's wait short, and a dim terminal line says "Paste
  stopped: n of m lines were sent."; a timeout shows
  `[data-paste-ended=timedOut]` with the core's message and
  `[data-paste-dismiss]`. Still every paste through `pasteText` with the
  token and gates; the wait only paces `pasteEach`. A single line shows no
  bar. A group paste (`pasteLines`) keeps only the delay (each member's
  prompt is its own) and its members share one stop per plan token in this
  window (`groupStops` in `TerminalSession`'s module script): Stop or a typed
  key stops every member's part, also one queued and not begun. Known limits:
  members in another window are not stopped (separate JS contexts); a line
  that leaves no prompt (motd banner, `[confirm]`, `load merge terminal`,
  heredoc) times out and stops a prompt-waiting paste; lines already sent to the core when Stop is
  pressed are not recalled; `mouse` input does not stop a paste. Tests:
  `tests/paste_wait.rs` (waits for the prompt against the device-mode SSH
  server, least wait, timeout naming the line, platform prompt, end and
  session close end a wait), `paste_safety.rs` (setting inherits, written,
  checked), `src-tauri` `tests/paste.rs` (the commands), `TerminalSession.test.ts`
  "a paste in flight". Smoke: in `pasteSafety` (bar and Stop).
- Command guard (#120, `src/guard.rs`, option B of the issue's memo). What
  is guarded on a host is `CommandGuard::for_platform(platform setting,
  workspace.platforms())` (`Workspace::command_guard(id)`): `guard::EVERYWHERE`
  (every host, no platform and a workspace's own definition included), plus
  `BuiltInPlatform::guarded_commands` of the built-in definition the
  setting finds *and* of every built-in whose shipped name or other name
  the setting gives (so a workspace that renames ios's other names keeps
  them), plus the definition's `guarded_commands` field (additions). The
  shipped lists are code, not `PlatformDefinition` fields, so outside the
  digest: `''` in `_platforms.yaml` (`workspace/platforms.rs` `changed()`)
  clears only additions, and approving a definition cannot drop them.
  Additions are in the digest (`GUARDED_COMMANDS` key) and `check()`
  (`guard::parse_commands`), and are used approved or not (they only ask).
  Command syntax: words, `rel[oad]` = shortest form + rest, `<asn>` = any
  one word, lower-cased; a line matches when its first words do. A line is
  cut at `;`, `&`, `|` (`parts`, remembering a single `|` before a part),
  then `command_words`: drops leading `RUNS_ANOTHER` (`do`, `ru[n]`,
  `sudo`, `bash`, `env`, `exec`, `nohup`, `command`) with the options after
  them (`-x`; `sudo`'s `SUDO_VALUES` `-u -g -h -p -C -D` take the next word
  too; `env`'s `NAME=value`), a leading `\` and the first word's path
  (`/sbin/reboot`, SR Linux's `/tools`), and `systemctl`'s options. Left
  alone (`left_alone`, reviews of #120), for the app's commands only (a
  `GuardSource::Workspace` one is matched as written): `NOT_GUARDED`
  (`reload cancel`), `clear` with the whole word `soft` not right after
  `vrf`, `format` after a single `|`. A command whose first word is `<...>`
  is refused by `GuardedCommand::parse`. `EVERYWHERE` has `wr[ite]
  e[rase]` (`wr e`), `shutdown <when>` (never bare `shutdown`, an IOS
  interface's), `systemctl reboot|poweroff|halt` and `isolate|start` of
  their `.target`s, `init`/`telinit 0|6` and `no rou[ter] bgp` (the issue's
  example; EOS and FRR take it without the AS number; every host, so hosts
  with no platform get it); NX-OS adds `no fea[ture] bgp`.
  `CommandGuard::default()` is `everywhere()` (never empty). `guard::asks(hits,
  environment, outside_production)`: production always, else the preference
  `Preferences.guard_outside_production` (default **true**: imports mark no
  environment, so off would leave most hosts unguarded; the question is
  rare), `preference-guard-outside-production`, carried as
  `PasteRules.guard_outside_production` (`OFF` has it false).
  Pastes: `plan_guarded_paste(text, safety, rules, guard)` (`plan_paste` =
  with `everywhere()`) sets `PastePlan.guarded: Vec<GuardHit { number, line,
  command, source }>` for lines sent with their line break only, and
  `confirm` if `asks`; one card (`PasteConfirm` `guarded` prop →
  `GuardedLines.svelte`, `[data-guarded=<n>]`, `[data-guarded-line=<n>]
  [data-guarded-source]`, Cancel focused). `SessionNow` gained `guard`
  (`SessionRecords::command_guard(session, workspace)`: the host's now, else
  `SessionRecord.guard` it opened with, else `everywhere()`), so it is no
  longer `Copy`; the gate plans with it and a guard changed since the plan
  is `SessionChanged` (the token covers the guard's answer, #116). Group and
  shown-sessions pastes (#119, the command window) go through
  `plan_guarded_group_paste`; `groupPaste.ts` merges the members' hits
  (`paste.ts` `guardedLines`, one entry per line with its sessions).
  Steps: `StepsPlan::guarded(guard)` (lines, then answers),
  `Permission { guard, guard_outside_production }` and `Permission::asks(plan)`
  (`confirms_steps` or the guard), used by `StepRuns::start` and by the
  shell's `steps_preview` (`StepsPreview.guarded`, `StepsConfirm` `guarded`).
  Not caught (documented in `docs/guide/sessions.md`): typed keys, shorter
  forms than given, aliases/macros/EEM, quoted commands, a command split
  over lines, config that cuts the device off. The per-platform forms come
  from documentation, not the lab. Tests: `tests/command_guard.rs`,
  `GuardedLines.test.ts`, `TerminalSession.test.ts` "a line that takes a
  device down". Jobs: pre-flight lists the hits and Start needs a yes
  (`jobs.md`). Smoke: in `snippets` (a pinned snippet with `reload`:
  the card names line 2, Cancel focused, nothing sent) and in the platforms
  part (`platform-guarded-commands` written as eos's difference, reset).
- Snippet steps (#23, `src/steps.rs`, `src/session/output_watch.rs`,
  `src-tauri/src/steps.rs`, `src/lib/steps.ts`, `StepsConfirm.svelte`).
  Decided for the ticket: snippets gain steps (no interpreter, no Python
  API); steps never run on the multi-send group (refused, one session at a
  time); the user's input during a run stops it and that input is not sent.
  Format: a `_snippets.yaml` entry with `steps` (a list: a line = send
  then wait for the prompt; or `{send, wait, timeout}`, `wait` = `prompt`
  | `none` (or `false`/null) | a pattern; a step needs `send` or `wait`),
  optional `answer` (map question pattern → line, null = empty), `stop`
  (a pattern or a list), `timeout` (seconds, 1–86,400, default 30); `text`
  and `steps` are exclusive, `answer|stop|timeout` only with `steps`.
  Patterns: literal text, `/…/` a regex; a literal `prompt`/`none` is
  written back as `/prompt/`. `Snippet.steps: Option<Steps>` (text empty
  then; `Snippet::with_steps`); `Steps::problem()` (checked on load and in
  `clean`), `variables()` (sends then answers), `fill(&Variables,
  Option<prompt>) -> StepsPlan` (`FillError::Missing|Invalid`; a filled
  line is cut at its first line break). `Workspace::plan_snippet_steps(name,
  host, answers)` fills from the host and uses `host_platform(id).prompt`,
  else `DEFAULT_PROMPT` (`\S*[>#$%]`); `expand_snippet(_for_each)` on a
  stepped snippet is `ExpandError::HasSteps` (so the group path refuses
  it; a job plans the steps instead, #162 part 2 in `jobs.md`); `NoSteps`,
  `BadSteps`.
  `StepsPlan::{len, lines, prompt, preview, digest}` (preview: answers,
  stops, then numbered steps, the core's words; digest: SHA-256 over the
  prompt, steps, waits, timeouts, answers and stops). A job runs a
  stepped snippet's steps on each host (`steps::run_in_job`, see `jobs.md`
  #162 part 2), never its lines. Running: `StepRuns` (one run per
  session; `start(manager, session, plan, &Permission, report)` needs a
  Tokio runtime, takes an `OutputWatch` before the first line). The gates
  are in the core: `Permission {safety, confirm_multi_line, previewed,
  confirmed, in_group}`, checked in order: `in_group` → `InGroup`,
  `previewed != plan.digest()` → `Changed` (the snippet, answers or host
  changed since the preview), unconfirmed where `confirms_steps` asks →
  `NotConfirmed`; then `AlreadyRunning|NotConnected`, `stop`, `running`,
  `user_input(targets, origin)` (every origin but `Reply` stops a run on a
  target and drops that target). Events `RunEvent::Step{index,count,doing}
  |Answered{index,question}` (never the reply) `|Ended{end,message}`;
  `RunEnd::Finished|Stopped{step,line,pattern,shown}|TimedOut{step,line,
  waiting_for}|CalledOff{step,line,by: User|Input|Paste}|SessionEnded`, serde
  `kind` camelCase. Engine: output as `PlainText`, looked in from the last
  send (the echo of the step's own line skipped), stops checked first, then
  the step's own pattern, then answers (the earliest match; consumed so it
  never fires twice; the step keeps waiting); the prompt = the current line
  matching `(?:prompt)[ \t]*\z`, only after output came since the last
  send, quiet for `PROMPT_SETTLE` (300 ms). A wait's timeout counts from
  its start, not from the last output. Line ending sent: `\r`. `wait: none`
  keeps the host's paste line delay. Output watch: `SessionManager::
  watch_output(id)` (connected only) → `OutputWatch::next()`, fed in
  `Link::forward_counted` beside the log, no part in flow control, keeps at
  most `WATCH_LIMIT` (1 MiB, oldest dropped), ends on `Closed` (a reconnect
  is a new connection); `SessionManager::is_connected`. Safety:
  `paste::confirms_steps(safety, pref)` = pref or production. Shell:
  `StepRuns` managed; `snippet_expand` returns `{kind: steps}` for a
  stepped snippet with nothing missing; `steps_preview {id, name,
  answers}` (`ready {preview, count, confirm, environment, digest}` |
  `missing`), `steps_start {id, name, answers, previewed, confirmed,
  onEvent: Channel}` (plans again, builds the `Permission`, `in_group` from
  `member_showing`; the core refuses), `steps_stop {id}`; `session_input` filters its targets through
  `user_input`. Interface: both windows' `sendSnippet` call
  `TerminalSession.runSteps(name, answers)` on `kind: steps`
  (variables asked first as for any snippet); it shows `StepsConfirm`
  (`[data-steps-confirm=env|none][data-steps-count]`,
  `[data-steps-preview]`, `[data-steps=cancel|run]`, Cancel focused on
  production), then the bar `[data-steps-run=<snippet>][data-steps-step]`
  with `[data-steps-answered]`, `[data-steps-stop]`, and when ended
  `[data-steps-ended=<end kind>]` + `[data-steps-dismiss]`. Moving the
  session is refused while it runs (its Channel is this window's). Snippets
  view: `[data-snippet-steps]` mark, preview = first line sent; the editor
  edits the steps since #162 part 3 (next entry). Tests: `tests/snippet_steps.rs` (file format,
  round trip, problems, filling and platform prompt, never as lines,
  confirmation rule; runs over SSH device-mode, telnet login as steps,
  serial with the test as the device: prompt waits, answers, stops, the
  echo, own pattern, timeout, user stop, input stop, session end). Not
  covered: the shell commands and the interface's own tests (the smoke test's
  `snippetSteps` drives it, #73: the question with the core's preview and
  Cancel, Run to the bar's "Done", Stop, typing, a snippet changed after the
  preview refused). Known limits: no paging handling (a
  `--More--` waits to the timeout), no loops (conditions and kept values: next entry).
- Steps editor (#162 part 3; `src/lib/StepsEditor.svelte`,
  `src/lib/stepsDraft.ts`, `SnippetEditor.svelte`). Core: `Steps::check()
  -> Vec<StepProblem { field: StepField, message }>` (serde: `StepField` is
  `{kind: steps|snippetTimeout|send|wait|timeout|condition|capture|
  captureName|answerWhen|answerSend|stop, step?, index?}`, steps and
  captures counted from 0), every problem of `Steps::problem()`'s rules with
  its field (a test keeps the two agreeing on yes/no). Shell:
  `steps_check { steps }` (`src-tauri/src/steps.rs`, no workspace lock, no
  session) = `Steps::check`. Interface: `checkSteps`, `fieldKey` (`send:1`,
  `capture:0:2`, `stop:0`, `steps`) in `steps.ts`; the editor keeps a draft
  with every field a string (`DraftSteps`: `toDraft`, `toSteps`: empty send
  = no line, empty timeout = the snippet's, a timeout that is no whole
  number = 0 so the core refuses it; `fromText` turns the lines of a text
  into steps) and asks `steps_check` on every change (only the latest
  answer counts); Save is off while a problem shows and `save()` asks the
  core once more and refuses (`data-snippet-error`) before `snippet_save`
  with `text: ""` and the steps. Unsaved: `changed` includes the steps as
  serialised, so `registerSnippet`'s prompts (tab close, quit, workspace
  switch) cover them. Save is the existing `Workspace::save_snippet`, which
  rewrites the file (comments do not survive; unchanged since #23). No
  secret field: the format stores answers as templates, so a secret is a
  `{{password}}`-style variable asked masked at run time (the editor says
  so beside Answers); no named-secret reference exists in this format and
  none was added. The editor cannot run steps: the preview, digest and
  production confirmation are untouched. Markers: `[data-steps-editor]`;
  per step `[data-step=<n>]` with `[data-step-field=send|wait|waitPattern|
  condition|conditionPattern|timeout|captureName|capturePattern]` and
  `[data-step-up|down|remove|add]`, `[data-step-capture-add|remove]`;
  answers `[data-answer=<n>]` `[data-answer-field=when|send]`
  `[data-answer-add|remove]`; stops `[data-stop=<n>]` `[data-stop-field]`
  `[data-stop-add|remove]`; `[data-steps-timeout]`; a problem
  `[data-step-problem=<fieldKey>]` (role alert); `[data-steps-problems=<n>]`
  on `[data-view=snippet]` while any; `[data-snippet-use-steps]` (text to
  steps). Tests: `tests/steps_editor.rs`, `SnippetEditor.test.ts`,
  `stepsDraft.test.ts`, the smoke step in `snippets` (bad pattern shown and
  Save off, fixed, file checked). Known limits: no way back from steps to
  text. A step's send is a line, just Enter (`send: ""`, as `[confirm]`
  and "Press RETURN" need) or nothing (`DraftStep.sendKind`
  `line|enter|nothing`, `[data-step-field=sendKind]`); read steps are written
  back as read, a "line" left empty sends nothing. `Steps::problem()` is
  `check().first()` in words (`StepProblem::describe`), one copy of the
  rules; a failed `steps_check` shows as a `steps` problem and keeps Save
  off; timeouts are capped to u32 in `seconds()`.
- Record… (#162 part 4; core `crates/core/src/steps/record.rs`, shell
  `src-tauri/src/recording.rs`, interface `TerminalSession.svelte`,
  `recordedSnippets.ts`, `SnippetEditor.svelte`). Core: `Recordings`
  (managed by the shell; `start(manager, session, platform)` →
  `RecordError::AlreadyRecording|NotConnected|Pattern`, `recording`,
  `input(session, origin, bytes)`, `stop` → `Option<Recorded>` (`steps`
  and `notes`, shown in the draft), `discard`;
  `Debug` shows only a count). It only watches: an `OutputWatch` drained
  by a Tokio task (`OutputWatch::signal()` / `OutputSignal::changed`, new,
  so the task and the input both take output under the recording's lock)
  and, on each input, first; output is read in 16 KiB pieces through
  `PlainText`, deciding lines between pieces, so a long output never pushes
  an echo out. The shell's `session_input_now` gives it the input of `id`
  only (never another member's typing that reached it), after the writes,
  and only when `id` was among the targets written (not input a step run
  swallowed); `Reply` and `Mouse` origins are ignored. Rule per line sent
  (Enter; `\r\n` is one): `before` = the device's current line at its
  first key. An answer only when `before` does not match the platform
  prompt or `DEFAULT_PROMPT` at the end and reads as a question (ends with
  `?` or `:`, or holds `[confirm]`, `(y/n)`, `[y/n]`, `[yes/no]`,
  `(yes/no)`), and never the first line; otherwise a step. An answer's
  `when` = `before` trimmed, plain text, `/escaped/` if it would read as a
  regex; the first answer per question wins, and a second, different one
  adds a note; snippet-level answers, the format has no per-step answer.
  A step's wait comes from the `before` of the next step (or, at Stop, the
  `before` of a line being typed, else the current line): `Wait::Prompt` when the
  host's platform prompt matches it, else `/(?m)^<regex::escape(line)>[
  \t]*$/`, `Wait::Nothing` for an empty line, `Prompt` past
  `MAX_PATTERN_CHARS`. Secret (send or answer `{{password}}`, else
  `{{secret}}`, `_2`... per distinct question): `before` (when no prompt)
  matches the platform's `password_prompt`/`privilege_prompt`,
  `DEFAULT_PASSWORD_PROMPT` or `SECRET_QUESTION`; or the echo test fails
  (the device's line from the line's start, `before` stripped and
  trimmed, must equal the typed text; with Tab, arrows or other control
  keys the echoed text is the line, and an empty echo is secret; an echo
  cut off or dropped, or asterisks, is secret); or the line was typed
  ahead (its start is the previous sent line's start, so its `before` is
  not its own question). Telnet local echo (`Link::local_echo`) reaches
  the terminal and the log but not the watchers, so a password echoed only
  by the app is no echo. Inline values (any non-secret send or answer):
  `configs::mask_secrets` (the config backup's rules: `secret`,
  `password`, `key-string`, `authentication-key`, `pre-shared-key`, SNMP
  community...) then `SECRET_AFTER` (`key`, `community`, `md5`, `sha*`,
  optional `0-9` type, then a value; `NOT_SECRET_AFTER` exempts keywords
  like `generate`, `chain`, `rsa`, `ro`) replace the value with a fresh
  `{{secret}}`/`{{secret_n}}`, and a note names the step. First
  `mask_text`: after `password`, `passwd`, `secret` or `psksecret`, every
  word to the end of the line but the type words before the value
  (`SECRET_QUALIFIERS`, a digit, `level n`) and the rest from
  `AFTER_SECRET` (`role`, `privilege`), a type word that is the last word
  being the value; flags `-p`, `--password` (and `--secret`...) and
  `password= value` mask the next word; `name=value` where the name ends
  with those, `key` or `community`, up to a space or the closing quote; a
  line starting with `/` (RouterOS, `Rules::of`) takes only the `=` form
  and skips the other rules, and on a menu with a `community` or `secret`
  word masks `name=` too. A line ending inside a value makes every line after it
  at a prompt ending in `>` (other than the one the value was typed at)
  a fresh `{{secret_n}}` with a note, until a line comes at another
  prompt (test server: device-mode `multiline`, `CONTINUE`, `.` ends). Platforms have no
  `secret` pattern, so these rules are the net for all. Typed text and the kept device text are
  `Zeroizing`, wiped when decided, on discard and on drop; the kept text is
  trimmed to what pending lines need (max 1 MiB). Shell:
  `session_record_start {id}` (async; platform via `snippet_host` +
  `host_platform`), `session_record_stop {id}` → `{steps, notes}` or null,
  `session_record_discard {id}`; `session_discard` discards too.
  Interface: `TerminalSession` prop `onrecorded(recorded)` (App passes it in
  the main window while a workspace is open; session windows do not), the
  menu's `[data-session-action=record]` (`data-record-start`) while
  connected, then `record-stop` / `record-discard`; the header's
  `[data-recording]` with `[data-recording-stop]` and
  `[data-recording-discard]`; a reconnect discards it (written dim in the
  terminal), so does closing the tab (the shell); `moveRefusal` while
  recording; Stop with no step writes a dim line and opens nothing. App's
  `showRecorded` keeps the steps under a key (`addRecorded` →
  `recorded:<n>`, never one in use) and opens the snippet view with that
  subject; the editor starts as a new snippet with those steps, unsaved
  (`[data-snippet-recorded]` note, the notes in
  `[data-snippet-recorded-notes]` / `[data-snippet-recorded-note=<i>]`),
  forgets them on save or when the tab goes. A subject is a recording only
  while the map holds it (`isRecorded`), so a snippet named `recorded:<n>`
  opens as itself; a missing subject of that form (after a restart) shows
  "closed without being saved" (`looksRecorded`). The tab's title is
  "Recorded snippet". Tests:
  `tests/step_recording.rs` (typed lines become steps with whole-line
  waits and replay to the end; platform prompt waits, an unknown prompt's
  line, a pasted line; a no-echo password at `Password:` is
  `{{password}}` and not in the steps' `Debug`, JSON or the recordings'
  `Debug`; a no-echo line at a prompt is `{{secret}}`; `ask` ...
  `[confirm]` answered `y` is an answer, Ctrl+C drops a line; discard;
  not connected; inline secrets (`username x secret`, `enable secret`,
  `snmp-server community`, `pre-shared-key`, `key-string`,
  `authentication-key`, `md5`, pasted and recalled lines) are
  placeholders, never in `Debug`; a type-ahead password; asterisk echo; a
  prompt in pieces; a second answer dropped with a note; a telnet local
  echo password at `Kennwort:`), the test server's new device-mode
  `ask <text>` (`CONFIRM`, `CONFIRMED`) and `EchoStyle::Stars`; vitest "recording a session" in
  `TerminalSession.test.ts` and "a recording's steps" in
  `SnippetEditor.test.ts`; smoke `recordSteps` (after `snippetSteps`, on
  `snip-r1`: menu, header mark with Stop and Discard, `size` and `term`
  typed with the terminal focused, Stop, the draft's sends and waits,
  unsaved, nothing written, Cancel). Not verified: a real device's line
  editing (Tab completion and history are taken from the echo by design,
  untested; the test server does not edit lines), the smoke steps (not run
  here). Known limits: the recording starts blind to the prompt already
  shown (the first line is always a step); lines sent by a snippet's steps
  are not recorded; a reconnect ends it; not offered in session windows;
  lines typed ahead (a fast multi-line paste) are all `{{secret}}`; an
  inline secret after a keyword the rules do not know is recorded as
  typed.
- Kept values and conditions (#162 part 1; jobs are part 2, in `jobs.md`;
  the editor and Record are later parts). Format: a step mapping takes `capture: {name: pattern}`
  (one or more) and `if: pattern` or `unless: pattern` (not both; a step
  with either is always written back as a mapping). Model: `Step.condition:
  Option<Condition::If|Unless(String)>`, `Step.capture: Vec<Capture{name,
  pattern}>` (serde camelCase, both default; builders `only_if`, `unless`,
  `capturing`), `Steps::keeps(name)` / `Step::keeps` (case ignored).
  `Steps::problem()` adds: a condition on step 1, a capture on a `wait:
  none` step, a capture name that is no variable name, a line using a kept
  name at or before the first step that keeps it, an answer using one;
  `fill` now refuses steps with a problem (`FillError::Invalid`).
  `Steps::variables()` leaves kept names out (never asked). Filling:
  `Template::fill_except(values, later)` (crate) → `Vec<Filled::Text|Later>`,
  cut at the first line break (`one_line_parts`); `PlannedStep { send:
  shown line with {{name}}, parts, condition: Option<(bool, Pattern)>,
  captures }`; `lines()`, `guarded`, `unencodable` see the shown line.
  Digest: a line with a kept part is hashed part by part (so a host value
  spelled `{{version}}` differs), then per step `\0always|\0if|\0unless` +
  pattern, the capture count, each lowercased name + pattern. Preview:
  "2. Only if the last output showed “p”: send “…”, wait for …; then keep
  {{v}} from “p”" ("Unless the last output showed …"). Runtime (`Runner`):
  `last_output` = `Screen::since(mark, echo)`: from `Screen::mark()` (after
  the line is sent; `dropped` + `from`, so it survives the 64 KiB trim) to
  `Screen.ended` (set by `consume`), the echo of the step's line left out;
  set only after a step that ran and waited (skipped and `wait: none` steps
  keep the one before; empty before step 1). Condition false →
  `RunEvent::Skipped{index,count,doing}`, nothing sent. After the wait,
  each capture: `Pattern::keep` = group 1 if it took part else the whole
  match, `trim()`; none or empty → `RunEnd::NotKept{step,line,name,
  pattern}`; `unsafe_value(value, encoding)` (pub) → `RunEnd::Refused{step,
  line,reason}`; else `kept.set` + `RunEvent::Kept{index,name,value}` (the
  value is device output the terminal shows already). Before sending a line
  with kept parts (`line_of`): a name not kept (its step skipped) →
  `Refused`; any control char → `Refused` (second check); the filled line
  hits the session's `CommandGuard` while the shown line does not →
  `Refused` ("can take a device down"); the guard comes from
  `Permission.guard`, the encoding is the open session's (as at start).
  Injection decision (after review): refuse, never strip or cut. A kept
  value is an allowlist, `kept_character` (pub): ASCII alphanumerics and
  `. _ : / @ + , = -` only (no blank, `|;&$()` backtick, quotes, `\`,
  `<>!#*~{}[]%^`, `?` the IOS help key, nothing outside ASCII so no
  Cf/Zl/Zp or look-alikes; parentheses left out on purpose, so IOS
  versions such as `15.2(4)M3` are refused: write the pattern to keep a part).
  Order of checks in `unsafe_value`: over `MAX_KEPT_CHARS` (256), CR or
  LF, `char::is_control`, unencodable in the session's encoding, the
  allowlist, then a leading `-` (option injection: `ssh {{host}}` with
  `-oProxyCommand=…`). No per-capture opt-in for a wider set (left for
  later if needed); a value is still any word or URL within the allowlist,
  so the guide tells users to anchor patterns to a known label. Guard:
  `line_of` compares the commands the guard finds in the filled line and
  in the shown line and refuses if they differ, each case worded: a new
  hit, another command in place of the previewed one, or the previewed
  one dropped ("would no longer run “rel[oad]”, the command previewed and
  confirmed"; test with `reload {{when}}` kept as `cancel`, which
  `NOT_GUARDED` leaves alone). Preview: a step whose
  line uses kept values says "({{v}} kept from the device, filled as it
  runs)". A condition whose earlier steps all `wait: none` is a problem.
  Known limit: `Screen::since` leaves the echo out only when the output
  starts with the line as sent; a long line the device wraps or redraws
  (an inserted CR, spaces) is kept with its echo, so a capture or condition
  can match text of the line itself (the same limit as the window's echo
  skip for waits and stops). Patterns (all of them): at most
  `MAX_PATTERN_CHARS` (1024) chars, compiled with `RegexBuilder`
  `size_limit`/`dfa_size_limit` 1 MiB; the regex crate matches in linear
  time, the text is at most `KEPT_TEXT`. No `/…/m` flag syntax: inline
  `(?m)`/`(?s)`. Interface: `SnippetSteps` step `condition?`, `capture?`;
  `stepsText` adds `if p` / `unless p` / `keep {{v}} from p`
  (`steps.test.ts`); `RunEvent` `skipped` (bar: "skipped (…)") and `kept`
  (bar `[data-steps-kept]` "; kept {{v}} = value"); `RunEnd` `notKept`,
  `refused` (`[data-steps-ended=notKept|refused]`). Tests:
  `tests/snippet_steps.rs` (file format and round trip, problems, preview
  and digest, runs over SSH device mode: a kept value fills a later line,
  if/unless with skipped steps, a value with a line break, a value that
  makes `reload`, a pattern that does not show, a kept name whose step was
  skipped, `unsafe_value`). Smoke: `snippetSteps` "Smoke keep" (the
  preview's three lines, `size` kept into `later 0 kept-<rows>`, an
  `unless` step skipped). Not done: the progress line taken for a prompt
  (`Copying... 50%`, guide's Limits) is unchanged.
- A paste stops a run whole (`StepRuns::user_input_of(targets, origin,
  paste)`, shell `session_input { .., paste }`). The interface sends each
  line of a paste as its own `session_input`, all with one id
  (`newPasteId()` in `pasteEach`, passed by `TerminalSession`'s input
  callback for `pasted`/`group-paste` lines). A pasted line that stops a run
  ends it with `CalledOff::Paste` ("none of that paste was sent") and the
  core remembers the id per session (`Runs::refused`, the last one): the
  paste's other lines on that session are refused, typed input and a paste
  with another id go through, replies are never touched. Without an id
  (`user_input`) only the stopping call is dropped. Tests: `snippet_steps`
  (`a_paste_that_stops_the_run_is_refused_whole`, `a_group_paste_line_...`).
  Looked at, not changed: after a `wait: none` step the unread output is
  not discarded (the watch is read in the next wait, after the next line's
  `Screen::sent`, so it counts for that wait); only the last step's output
  is never looked in, by design.
- Keys of the announced terminal type (#109, `crates/core/src/keys.rs`;
  user page `guide/sessions.md`, "Keys of the terminal type"). The core
  translates, in the same place as Backspace and Delete (#100):
  `KeyMap` gained `terminal: Option<TerminalType>` (`KeyMap::of` takes the
  host's resolved `terminal_type`; `without_terminal()` for sessions that
  announce none), and `SessionRecords::route_input` already looks each
  target's `KeyMap` up, so a key typed in the multi-send group reaches each
  member as its own type has it (targets with the same bytes are written
  together). Why the core and not the interface: the interface knows the key
  but not the targets' types (a group mixes them); the core knows each
  record. The interface keeps sending xterm.js's own bytes, and
  `Key::parse` recognises them: `ESC O P..S` and `ESC [ 1 ; m P..S`
  (F1-F4), `ESC [ n ~` (n = 15 17 18 19 20 21 23 24 for F5-F12, 2 Insert,
  3 Delete, 5 PgUp, 6 PgDn, each optionally `; m`), `ESC [ H`/`ESC O H`/
  `ESC [ 1 ; m H` (Home), the same with `F` (End), unmodified arrows. Only
  a typed lone key counts (a paste or reply is never touched; `is_key`).
  Modifiers are dropped for the three tables (those terminals have none).
  `xterm` and `xterm-256color` are `Sends::Same` for everything, so
  xterm.js's behaviour is exact. Tables, from terminfo (ncurses 6.5,
  `infocmp -x vt100|linux|ansi|xterm`, read in WSL; the entries' `kf*`,
  `khome`, `kend`, `kich1`, `kdch1`, `knp`, `kpp`, `ka1..kc3`, `kent`):
  vt100 F1-F4 `ESC O P Q R S`, F5-F10 `ESC O t u v l w x` (terminfo kf5-kf10;
  the real VT100 has no such keys, terminfo maps them onto the keypad's),
  F11 F12 Home End Insert PgUp PgDn as xterm.js sends (no capability, `Same`), Delete
  `ESC [ 3 ~` (so `delete_key` still decides), arrows unchanged (DECCKM, as
  xterm.js tracks it). linux: F1-F5 `ESC [ [ A..E`, F6-F10 `ESC [ 17~ 18~
  19~ 20~ 21~`, F11 F12 `ESC [ 23~ 24~`, Home `ESC [ 1~`, End `ESC [ 4~`,
  Insert `2~`, Delete `3~`, PgUp `5~`, PgDn `6~`, arrows unchanged. ansi
  (terminfo has only `khome=ESC [ H`, `kich1=ESC [ L`, `kcbt`, the arrows
  `ESC [ A..D`): F-keys End PgUp PgDn as xterm.js sends, Home `ESC [ H`, Insert
  `ESC [ L`, Delete `ESC [ 3 ~`, arrows always `ESC [ A..D` (no DECCKM).
  Backspace and Delete rewriting (#100) runs on the result, so
  `delete_key` applies on every type. Applied only for SSH and telnet
  records (`SessionRecord::for_host`; serial and local announce nothing),
  re-read on reconnect (`reconnected` keeps a record that announces none).
  Application keypad (DECKPAM) is the one place the interface takes part:
  xterm.js tracks `terminal.modes.applicationKeypadMode` (`ESC =` / `ESC >`)
  but sends the keypad's plain characters; `src/lib/keypad.ts`
  `applicationKeypadKey` (used in `TerminalSession`'s `terminalKey`, with the
  other keys the terminal takes) sends xterm's application sequences
  (`ESC O p..y`, `j k l m n o X M`) as typed input while the mode is on, with
  NumLock on (`key` is a character; the navigation keys the keypad sends
  with it off are xterm.js's) and no Ctrl/Alt/Meta. The core maps them: vt100
  keeps digits, Enter, `-`, `.` and `,` (terminfo `kc1 ka1 ... kent`), `+`
  becomes `ESC O l` (its comma key), `*` `/` `=` become plain characters
  (no such keys); every other type gets the plain character back, so the
  keypad is unchanged for them. Known limits: the mode is the source
  terminal's (a group member's own mode is unknown); no PF1-PF4 on
  NumLock `/` `*` `-` (they would clash with F1-F4's bytes); no other
  emulations (no vt220, no SCO `ansi` F-keys, no shifted F-keys of linux);
  a key a type has no terminfo entry for sends xterm.js's own sequence
  (review decision: it has no expectation, and PuTTY or SecureCRT in VT100
  mode send something too); a session announcing no type (local, serial) gets
  the keypad's plain characters back. Tests: `tests/key_map.rs`
  (every key per type, modifiers, keypad, origins, the group routes, the
  transports, reconnect), `keypad.test.ts`, `TerminalSession.test.ts`
  ("the keypad in application keypad mode"). Smoke `terminalKeys` (written,
  not run): vt100, linux and xterm hosts through the test server's `keys`
  command (`testing.md`).
- Input origins (#34, `src/lib/terminalInput.ts`; for multi-send, #33).
  `terminalInput(terminal, onInput)` replaces `onData`/`onBinary` in
  `TerminalSession`: each `Input { data, binary, origin }` has origin
  `typed | pasted | reply | mouse`; only typed is shared (since #123; a
  paste reaches the group only as a group paste, "Multi-send safety").
  Every origin still goes to the terminal's own session. A typed lone
  Backspace (`0x7F`) or Delete (`ESC [ 3 ~`) may reach a device as another
  byte (the `backspace` and `delete_key` settings, #100; `workspace.md`):
  `SessionRecords::route_input` rewrites only that, per target. Mechanism:
  xterm.js's internal `_core.coreService.onUserInput` fires synchronously
  just before `onData` only for user input (`wasUserInput`: keys, IME
  composition incl. its `setTimeout` paths, pastes, mouse); everything
  else is a reply (DSR/CPR, DA, DECRQM, CSI t reports, OSC colour
  answers, DECRQSS, focus reports). Mouse reports are user input to
  xterm, so they are recognised by `window.event instanceof MouseEvent`
  (wheel arrows in full-screen programs and alt-click cursor moves count
  as `mouse` too); `onBinary` is always mouse. `input.paste(text)` (used
  by `pasteText`, so every paste and snippet with text) marks its data `pasted`.
  Text the system enters into xterm.js's text box as an `input` event
  (`insertText` from an input method, dictation, clipboard history, a
  typing tool) that holds a line break is taken by `TerminalSession`'s
  capturing `oninput` and goes to `pasteText` instead (#187); without a
  line break it types as before. Any typed input that is not
  `isTyping` (`terminalInput.ts`, the core's rule mirrored: an IME commit of
  several lines through `compositionend`, a commit longer than
  `MAX_TYPED_BYTES`) also goes to `pasteText` from the input callback. Such
  a commit is then a paste in every way: it is sent inside the
  bracketed-paste markers when the device's application has turned them
  on, and in the multi-send group it goes out as a group paste, not as
  typing. The routes were simulated in the interface tests (`insertText`, composition
  events), not tried with the platform's features: which of Win+V, Win+H,
  the emoji panel, IMEs, IBus and Fcitx deliver several lines this way is
  #218.
  If the internal hook is missing (xterm upgrade), `terminalInput` throws
  (since #71; before, all but our pastes were `reply`, so typing never
  reached the group nor stopped steps, with only a warning logged): the
  interface tests (`terminalInput.test.ts`, `testing.md`) run against the
  installed xterm.js and fail first. Smoke: `inputOrigins`
  calls `.terminal`'s `input.record()` (off by default: typed input holds
  passwords), then reads `input.recent()` (last 64); the scripted shell has
  `query` (sends `ESC[6n ESC[c`) and `mouse on|off` (1000 + SGR 1006).
- Hex view (#108, `src/lib/hexdump.ts`, `HexView.svelte`; interface only).
  `HexCapture` is a 64 KiB ring (`HEX_CAPTURE_BYTES`) of the bytes the
  session sent, fed by `TerminalSession`'s `onOutput` before `deliver` (a
  copy only: the acknowledgement is not touched, so it cannot stall reading,
  and the terminal, the bell scan and the core's log are unchanged). It runs
  while the view is open only: `TerminalSession` creates it when the switch
  turns on (no copy of a session's output is kept for nobody), drops it on
  close, and pushes only while not paused (`hexPaused`, the terminal's; the
  view gets `paused` and `ontogglepause`). Offsets count the bytes captured,
  the first kept one included; `tail(n)` draws the newest `n` lines (512).
  `formatHexDump(bytes, offset)`: 8 hex digits, 16 bytes a line with a gap
  after the eighth, `|ascii|` (0x20..0x7E, else a dot), a partial last line
  padded. The session menu's `[data-session-action=hex-view]`
  (`[data-hex-toggle]`, `checked` so `menuitemcheckbox`; no key, so
  `RESERVED_KEYS` is unchanged) toggles the pane-scoped panel
  `[data-hex-view]`, a row of the body grid below the terminal (which
  refits through its ResizeObserver): `[data-hex-dump]` (a `pre`), `[data-hex-note]`,
  `[data-hex-pause]` (capture off, `[data-hex-paused]` shown), `-copy` (the
  dump as text to the clipboard), `-clear`, `-close`; Escape closes. It
  redraws at most every 200 ms while open, and follows the newest bytes
  unless scrolled up. Nothing is sent to the device. Tests: `hexdump.test.ts`
  and the "hex view" block of `TerminalSession.test.ts`; the smoke test opens
  it on a connected session, runs `lines 5` and finds the bytes of "line " in
  the hex column,
  clears and closes. Limits: bytes only from when the view was opened (moving the session
  to another window closes it); no search in the dump.
- Multi-send (#35, `layout/windows.rs`, `SessionManager::write_to_each`).
  One group for the app (#83), in `Windows`, whatever window each member
  is in: `group()` (`Member { window, tab }`, join order),
  `window_group(window)` (that window's member tabs, serialised as the
  window's `group`), `in_group`, `join_group(window, tab)` /
  `leave_group` (no-ops change nothing), `join_pane(window, pane)`,
  `end_group`; every group change raises every window's revision.
  Closing or dismissing a tab (or closing or resetting its window) drops
  it, moving keeps it, new/duplicated tabs start outside, a tab can join
  before its session is known; not persisted. `Windows` also maps tabs
  to sessions (`attach_session(window, tab, session)`, not serialised, no
  revision bump): the shell attaches in `session_open` /
  `session_duplicate` (both take `tab`, the window is the caller).
  `input_targets(session, origin)` (#123; `InputOrigin::Typed|Pasted|
GroupPaste|Reply|Mouse`, kebab-case over IPC): typed = every member's
  session (any window) if its tab is a member, else just itself; a group
  paste's line = itself while a member shows it, else nobody (it left,
  closed or the group ended mid-paste); pasted, reply, mouse = itself,
  whatever the group. **Only typed input fans out**: a paste reaches the
  group only as a group paste (below), so a paste begun outside the group
  stays its tab's if the tab joins while it is asked about or its lines
  still go. Since #87 a member that moves keeps
  its place in the group (`Windows::move_session`); see "Multi-send
  across windows" below.
  `write_to_each(&[id], bytes)` → `Fanout { written, skipped }`: skips
  unknown, closed and still-connecting sessions (a `connected` flag the
  `Link` sets), never stops on one. Never half a line (#118): `group_line(&targets, bytes)`
  decides, once for the whole group, which targets may receive typed
  input: the line being typed (`GroupLine` in the manager's `Inner`) is
  begun by the members connected at its first key; one that connects or
  joins the list afterwards, or that was in the line, dropped and came
  back, is left out until the line ends (Enter, LF or Ctrl-C last in the
  bytes, or `GROUP_LINE_PAUSE` = 3 s with nothing typed;
  `with_group_line_pause` for tests). `write_to_each` = `group_line` +
  `write_to_sessions` (no line rule: one route of a split key, a reply, a
  mouse report, a paste's line). Fewer than two targets never begin, end
  or change the line, so input to one session cannot let a waiting member
  in. The shell's `session_input` calls `group_line` for typed input
  before `route_input` splits Backspace and Delete (#100) and writes each
  route with `write_to_sessions`. `waiting_for_line(&[id])` → the
  connected ones being skipped. Shell: `group::GroupWaiting::announce`
  (after a typed `session_input`, one look after the pause pending at a
  time) emits `multi-send-waiting` (session ids, only on change, and once more
  after the pause); interface `multiSend.svelte.ts` +
  `MultiSendWaiting.svelte` in the session's multi-send marker
  `[data-waiting-for-line]` "· waiting for the next line"; vitest
  `MultiSendWaiting.test.ts`, smoke step in `multiSend`. Known limits: the pause
  lets the tail through (`no ip`, 3 s, `route`); a tab that is itself the
  new member does not get its own keys until the line ends; the
  tab strip does not show it (the App has no session id per tab), only the
  header does. Tests (`tests/multi_send.rs`):
  `a_member_that_connects_in_the_middle_of_a_line_waits_for_the_next_one`,
  `a_member_that_joins_in_the_middle_of_a_line_waits_for_the_next_one`,
  `a_pause_with_nothing_typed_or_a_ctrl_c_starts_a_new_line`,
  `a_member_that_drops_in_the_middle_of_a_line_and_reconnects_waits_like_a_new_one`,
  `input_to_one_session_never_lets_a_waiting_member_in`. Shell: `session_input { id, data,
  origin }` (routed through `input_targets`), `session_write` stays
  for this session only (input while not connected);
  `LayoutEdit::JoinGroup|LeaveGroup|EndGroup`.
  Interface: `TerminalSession`'s `terminalInput` callback sends every
  input through `Session.input(bytes, origin)` while connected (a line of
  a group paste as `group-paste`), else through `Session.write` (so a
  connecting member's typing reaches nobody; resize and break are per
  session anyway); props
  `tab`, `groupSize` (null: not a member), `ontogglegroup`, `onendgroup`. Markers:
  `.session[data-multi-send=receiving|not-receiving]`, the header
  marker `[data-multi-send-bar][data-group-size]` ("Multi-send n") with
  `[data-not-receiving]`, the session menu's `[data-end-group]` and
  `[data-multi-send-toggle=join|leave]` entries (#67),
  tabs `[data-multi-send=…]` + `[data-tab-multi-send]` ("MULTI"),
  `--multi-send*` tokens. Ctrl+Shift+M toggles the active tab.
  Impossible to miss (#117). Core: `Windows::group_overview(state)` →
  `GroupOverview { revision, sessions, production, members }`
  (`layout/overview.rs`; `OverviewMember { window, tab, session, name,
  production, link }`, `Link::Connecting|Connected|Closed`; the name is the
  tab's own name if it has one; a member whose session is not known yet is
  connecting and not production; `production` counts members whose host is
  production now, the shell passing `PasteSafety::always_confirms`), tested
  in `tests/group_overview.rs`. Shell (`group.rs`): `group_overview` (any
  window, member or not; reads the records and the relays' reported state)
  and `LayoutEdit::LeaveMember { window, tab }` (the list's Leave for a
  member in any window; `EndGroup` already ends the app's group from any
  window). Interface: `GroupStatus.svelte` in `StatusLine` (props `layout`,
  `onedit`, so App and SessionWindow both show it): `[data-status-group]
  [data-group-sessions][data-group-production]` "Multi-send: n sessions, m
  production" (production colours when m > 0), read again whenever the
  layout's `groupRevision` moves, on the shell's `workspace-changed` (a host
  marked production while the group stands, `onWorkspaceChanged`), and
  every second while the list is open (a member's state changes without
  the group moving), its answer kept in `groupState.svelte.ts` (`groupView`) for
  the terminals; the list `[data-group-list]`, rows
  `[data-group-member=<name>][data-group-link]
  [data-group-member-production]`, `[data-group-leave]`, `[data-group-end]`,
  fixed above the status line (which clips), Escape or a click outside
  closes. `TerminalSession.svelte` (hot file, kept small: a prop-less read
  of `groupView`, a frame and a warning): `.group-frame`, a 2 px dashed
  `--multi-send` frame over the body inside the environment's solid border
  (production's 3 px edge), no clicks taken; `[data-group-warning]`, in the
  focused member only, "Multi-send holds n production device(s): what you
  type here reaches it/them". Tests: `GroupStatus.test.ts`, the frame tests
  in `TerminalSession.test.ts`; smoke `multiSend` (status line, frames, list,
  Leave, then with a production member the frame beside the production
  edge, the warning in production and lab members, the list's mark) and
  `sessionWindows` (both windows say it). Not done: the list does not name
  which window a member is in; a member joined before its session was known
  counts as connecting and not production until the group or the workspace
  next changes (`attach_session` does not move the group revision); no smoke
  step leaves a member from another window's list (the unit test and the
  core cover it).
  Tests: `tests/windows.rs` (group, across windows; #123's routing by
  origin, group paste checks and join checks), `tests/multi_send.rs` (SSH,
  telnet, serial members; #123: a paste begun before its tab joined, replies
  and mouse reports staying local, a member closing or leaving mid-paste,
  a serial break in a member). Smoke: `multiSend` (after `tabsAndPanes`, on
  three of its sessions).
- Multi-send safety (#36, `paste.rs`, `Windows::join_pane`,
  `Workspace::expand_snippet_for_each`). Joining: `PasteSafety::
confirms_joining()` (production, whatever the paste preference);
  `confirm_joining(&[(id, safety)])` → the ids to confirm. Shell
  `group_join_check { joining: [{tab, safety}] }` → tab ids;
  `LayoutEdit::JoinPane { pane }` (`join_pane` adds the pane's
  non-member tabs in order, returns them; none → no revision bump).
  Interface: `join(tabs, edit)` in `App.svelte` (header toggle,
  Ctrl+Shift+M and the tab bar's `[data-join-pane]` all go through it)
  shows `ConfirmJoin.svelte` (`[data-confirm-join][data-join-count]`,
  `[data-join-production=name]`, `[data-join=cancel|join]`, Cancel
  focused); a pane that gained a tab while asked is asked again. Since
  #123 the shell enforces it: `JoinGroup { tab, confirmed }` / `JoinPane
  { pane, confirmed }` (`confirmed`: the question was answered) go
  through `Windows::join_group_confirmed` / `join_pane_confirmed (window,
  tab|pane, confirmed, safety)`, `safety` being the shell's record of
  each session (`SessionRecords::paste_safety`, as `group_members`
  gives a member's); unconfirmed, a production session is refused
  (`LayoutError::JoinNotConfirmed(tabs)`: "a production session joins
  the multi-send group only once its question is answered, so nothing
  joined", the whole pane join too), and so is a tab whose session is not
  known yet (`JoinBeforeSession`); a member already in is not asked
  about again. The interface sends `confirmed: true` only after the
  user's yes, and says a refusal ("Cannot add to the multi-send group:
  …": App's edit error, a session window's error line). Every way of
  joining goes through these two (Ctrl+Shift+M, the session and tab
  menus, `[data-join-pane]`, a session window's toggle); a tab moved to
  another window is not a join (it keeps its place, its join was
  checked). Known limit: a member whose host becomes production after it
  joined stays in. Pastes: `plan_group_paste(&[(text, safety)], confirm_pref)`
  → `GroupPastePlan { members: [PastePlan], confirm (any member's own
plan asks), environment (strictest: production > staging > lab) }`;
  shell `paste_plan_group { members: [{text, safety}] }`. A member's
  `pasteText` hands the text to `ongrouppaste` (since #87 the window's
  `GroupPaste.paste`, queued): members = connected group tabs, the
  pasting one first; one
  `PasteConfirm` with `members` (`[data-paste-members=n]`,
  `[data-paste-member=name]`, a member filled differently shows its own
  text in `[data-paste-member-text]`) over the pasting tab's slot (that
  tab closed or hidden cancels it); then
  `TerminalSession.pasteLines(lines, delay)` per member, all at once,
  each stopping when its own session ends or its tab leaves the group
  (#123). Those lines go as `group-paste` input (`pastingGroup`), not
  through the shell's fan-out, so nothing is sent twice. Typed keys still
  fan out in the shell. `pasteText(text, alone)` decides group or not
  once, when the paste starts; `sendText` (a snippet begun outside the
  group) passes `alone`. Snippets:
  `expand_snippet_for_each(name, &[Option<HostId>], answers)` → each
  member's lines, or `Missing` with every name some member lacks (once,
  snippet order); `None` = no live host (only the answers); a host gone
  from the workspace is `NoSuchHost`. Shell `snippet_expand_group`
  (`{kind: lines, members}` / `missing`); `sendSnippet` takes the group
  path when the tab is a member (`snippetTarget` then names the group)
  and goes to `GroupPaste.pasteEach` directly, so group snippets skip `pasteText`
  (the group paste path is their one way in). Since #123 that choice is
  made once, when the snippet is first sent, and kept through its
  variables question (`asking.group`, which the question's target names):
  begun outside the group it goes to its tab alone (`sendText`) even if
  the tab joined meanwhile; begun in it, it is the group's, and called off
  ("…is no longer in the multi-send group…") if the tab left.
  Tests: `tests/multi_send_safety.rs`, `tests/snippets.rs` (group),
  `tests/layout.rs` (join pane), `tests/windows.rs` (#123 join checks).
  Smoke `multiSend` adds a production
  host `ms-prod.yaml` (removed after): the shell refusing its unconfirmed
  tab and pane joins (`layout_edit` invoked from the page), pane and tab
  join questions, a member's Ctrl+C copy and Ctrl+Shift+F search staying
  local, a paste in the tab outside the group joining (Ctrl+Shift+M)
  while asked reaching it alone, one group paste question (production, 3
  members), the same question closed and the paste called off when a
  member leaves meanwhile (said in the Hosts view's `.edit-error`, nobody
  gets it), per-member snippet. Not covered by the smoke: a member
  closing mid-paste (core only: `multi_send.rs`).
- Multi-send across windows (#87). Core (`Windows`): `move_session` puts
  the moved tab in the member's place (join order kept; `hand_to_main`
  likewise); `group_revision()` rises on every change to the members
  (join, leave, a member's tab or window closing, reset, end), not on a
  move; `WindowView.group_size` (`groupSize`: members in every window);
  `paste_members(window, tab)` gives `[(Member, SessionId)]`, the one
  pasted in first, then join order, known sessions only, empty for a
  non-member; `member_showing(session)`: the member showing it now.
  One rule for every window since #123: a group paste goes to the members
  as they are when it is sent. `group_paste_members(window, tab)` →
  `GroupPasteMembers { revision, members }` (the group's revision with
  them), `GroupPasteRefused::NotAMember` for a tab not in the group;
  `group_paste_targets(window, tab, revision, &sessions)` → the member
  showing each session now (moved ones too), refused whole if the tab is
  no longer a member (`NotAMember`: "the tab pasted in is no longer in the
  multi-send group (it left, or the group was ended), so nothing was
  pasted") or the revision moved (`Changed`: "the multi-send group
  changed before the paste was sent, so nothing was pasted; paste again
  to send it to the group as it is now"). `WindowView.group_revision`
  (`groupRevision`).
  `SessionRecord::safety_in(workspace)`: the host's paste safety as the
  workspace sets it now, while `host_in`, else as it opened;
  `SessionRecords::paste_safety(session, Option<&Workspace>)` (none open:
  as it opened; no record: none). Tests: `tests/windows.rs` (kept in its
  place, handed to main, the group revision, paste members, member
  showing), `tests/session_record.rs`. Shell
  (`src-tauri/src/group.rs`): `tell_windows` (from `layout_edit`,
  `layout_reset` and `session_windows::announce`): when the group
  revision differs from the one last told (`Tabs.told`), every window is
  sent its view as `layout-changed` (to its label) and main the
  `snippet-target` again (which now has `member`). `group_members { tab }`
  (calling window) gives `{revision, members: [{window, tab, session,
  name, safety (safety_in), host (host_in), connected (the relay's
  reported state)}]}`, refused for a non-member (#123);
  `group_paste_send { tab, revision, members: [{session, lines,
  lineDelayMs}] }` (#123: the whole paste at once, checked by
  `group_paste_targets`, refused whole) emits `group-paste-lines { tab,
  session, lines, lineDelayMs }` to the window whose member shows each
  session now, the pasting window included; `group_paste_check { tab,
  revision }` refuses as it would (for the question closing);
  `session_safety { id }` (for a session window's join question). The
  shell no longer refuses a session window's group edits. Interface:
  `src/lib/groupPaste.ts`: `GroupPaste` (one per window, queued; its
  `window` is `thisSessionWindow()` or main) with hooks `terminals`,
  `ready`, `ask`, `withdraw` (#123: closes the open question as Cancel
  does), `failed`; `receiving(from)` (`{revision, members}`: connected
  members; this window's need a terminal), `paste(from, text)`,
  `pasteEach(from, receiving, texts by session)`, `groupChanged(revision)`
  (each window calls it from an `$effect` on its layout's
  `groupRevision`); `expandForMembers(name, members, answers)` (each
  member's `host`, so `snippet_expand_group`). Planning, the question and
  the lines are as in #36, but the members come from the shell; every
  member, in this window or another, gets its lines through
  `group_paste_send`; the receiving window's `GroupPaste` (it listens to
  `group-paste-lines`) calls the `pasteLines` of its terminal showing
  that session (in that tab, or another tab of the window). Since #123
  (one rule for both windows): the group changing while the question is
  open (a join, a leave, a member closing, the end, in any window)
  withdraws the question, and the paste is called off with the shell's
  reason (`group_paste_check`) through `failed` ("Cannot paste to the
  multi-send group: the multi-send group changed before the paste was
  sent, so nothing was pasted; paste again…"); a change the window had
  not seen yet is refused by `group_paste_send`, said the same way; a
  paste in a tab no longer a member (the group ended elsewhere) is called
  off and said ("…the tab pasted in is no longer in the multi-send
  group…"). A member gone from the receiving window as the lines arrive
  is said through `failed`; the others get theirs.
  `onLayoutChanged` adopts (revision-checked). `App` and `SessionWindow`
  both use it; `SessionWindow` adds `toggleGroup` (`sessionSafety`, then
  `joinConfirmations`, `ConfirmJoin` over the pane, `[data-pane-dialog]`),
  Ctrl+Shift+M, the end-group entry, the tab's member marker, the group
  paste question over the slot, group snippets, and `windowQuestionOf`.
  The main window's Snippets view names the group when the terminal used
  last is a member in a session window. Smoke: `sessionWindows` (the
  moved member stays, Multi-send 3 in both windows, typing both ways, a
  two-line paste in the session window asked once there naming 3 members
  and arriving once in each; from the main window a cancelled group
  paste reaching nobody and a confirmed one reaching the session
  window's member once; leave, join and end there shown in both
  windows); `safetyInSessionWindows` (prod-r1's join question there:
  Cancel, then Add to group). Not covered by the smoke: a group snippet
  across windows, a member ending mid-paste in another window, a member
  moving while the question is open (its lines then go through the shell
  to where it is). Known limits: a member's lines (since #123 this
  window's members' too) are not awaited by the pasting window's queue (each terminal queues
  its own pastes, so they stay in order per member); a member that moves
  to another window between `group_paste_send` and its window receiving
  the lines misses them (said in that window); members of the pasting
  window are judged connected by its own states, others by their relay's
  reported state; a session window's own pastes and markers still use the record's
  safety as it opened (#86), while the group question uses `safety_in`.
- Moving a terminal to another window (#84, `TerminalSession`,
  `src/lib/handover.ts`). `handOver()` (null while `moveRefusal()` gives a
  reason: not opened yet, connecting, a host-key, login or paste question
  open, the window's own question about it (`windowQuestion` prop:
  snippet variables, a group paste), or a paste still being sent:
  `pastes`, counted from queueing to the last line in `pasteText` and
  `pasteLines`) calls `Session.release()` (the shell's `session_release`, then waits
  until the channels have received up to the returned offset), lets
  xterm finish parsing, checks `moveRefusal()` again (a paste begun
  meanwhile stays: it reattaches and returns null), and serialises with `@xterm/addon-serialize`
  plus `unserializedModes`. From then on the terminal's unmount does not
  discard the session; `takeBack()` reattaches after a failed move. The
  receiving terminal (`source: { kind: "adopt", id, snapshot }`) writes
  the snapshot (or, when null, one dim line "--- earlier output was
  lost: the window showing it closed ---") before `session_attach`; its
  first state is the relay's last one unless a newer arrived; it sends
  its size to the device once attached, whatever it is; if it cannot
  attach, its going discards the session (`discardSession`). The menu
  entries are the `moves` prop (#85: `[data-session-action=open-in-window|open-in-window-<n>|dock|dock-all]`,
  disabled with the reason as its title). What moves: the screen, the
  scrollback, colours and attributes, the alternate screen with the
  normal one under it, application cursor keys and keypad, bracketed
  paste, insert, origin, reverse wraparound, focus reporting,
  wraparound, the mouse tracking mode (the addon), and the mouse
  encoding (SGR, SGR pixels) and a hidden cursor (`unserializedModes`,
  from xterm's internals). Lost: the scroll region, character sets, the
  cursor's style and saved cursor positions; the receiving terminal is
  sized afresh (the window is opened at the size that keeps the columns
  and rows where the screen allows), and a different size resizes the
  device. The scripted shell's `program` / `program off` (alternate
  screen, bracketed paste, application cursor keys) is for the smoke.

- Security review (2026-11-22): `linkHandler: { activate: () => {} }` in
  `TerminalSession.svelte`: OSC 8 hyperlinks a device prints open nothing
  (xterm's default asked with a dialog, then the window refused the
  window.open).

- Terminal input faults (#112). `altClickMovesCursor: false` in the
  `Terminal` options (an Alt+click sent arrow keys to the device).
  `PasteSafety.encoding` is the host's `encoding` setting, and
  `PastePlan.unencodable` the characters (each once) it cannot hold
  (`Encoding::unencodable`, what `encode` would send as `?`, the help key),
  `unencodableShown` the same by code (`U+200B`, `日 (U+65E5)`): never
  drawn, as an invisible or bidi character is outside every single-byte
  encoding. A snippet's steps do not go through the paste plan, so the core checks
  them itself (#224): `StepsPlan::unencodable(encoding)` /
  `unencodable_shown` over the lines sent and the answers (patterns are
  never sent), `StepRuns::start` refuses with `StartError::Unencodable` in
  the open session's encoding (`SessionManager::encoding`, as the paste
  gate), before the digest check, and `steps_preview` carries
  `unencodableShown` so `runSteps` says it before asking. Steps are
  refused in the multi-send group anyway, so there is no group case. Typed
  input is not checked (an IME can enter such a character; it goes out as
  `?`; the guide says so). Test: `tests/snippet_steps.rs`; smoke step in
  `snippetSteps` (the `snip-r1` host is windows-1252, a line with U+65E5 is
  refused naming it, no question). The note starts with CR LF, like the
  other terminal notes.
  `sendPaste` writes "Paste not sent: ..." on the terminal and sends
  nothing, and a group paste throws the same to the window's `failed`
  (no member gets anything). A paste dropped because the session closed
  (before it was planned, while asked about, or between its lines) says so
  the same way (`dropped`). xterm.js and its addons are pinned to exact
  versions in `package.json`; `xtermPin.test.ts` fails when the installed
  version differs or lacks what `terminalInput.ts` and `handover.ts` read.
  Not done, as they are features and not faults: dragging a tab between
  windows, and a local shell of the user's own choosing (ROADMAP, Later).
  Not covered by the smoke test: nothing on a screen changed.

- Input order (#220). `session.ts` sends a session's `session_input` and
  `session_write` through `sendInOrder`: one call in flight per session id
  (the next waits for the shell's answer to the one before; with none in
  flight a call goes at once), whatever the origin, so keys typed while the
  session opens (kept in `unsent`, sent when `openSession` resolves),
  replies, pasted lines and a group's typed line keep the order they were
  made in. Before, each was its own fire-and-forget `invoke`; the stand-in
  shell's tests (`input keeps its order`) answer later calls first and fail
  without it. Whether the real shell reorders requests is not known (they
  are separate IPC requests; Tauri gives no promise); the smoke step after
  "Dock back" types a line while the session opens and checks the listing
  it prints. A shell that never answers a call would hold back the input
  after it; Tauri always answers or rejects.

  The queue has an end, and what ends a connection waits for it (review of
  #230): a paste with no line delay is done in `pasteEach` once its lines
  are queued, so `giveUp` first awaits `session.drained()`: a dock or a move
  waits until everything this window sent has been answered, then releases
  (it is not a `moveRefusal`: a shortcut pressed right after typing must
  still move the session, the smoke test's Ctrl+Shift+N does). `close` and `discard` go out after the
  queue (`sendAfterInput`). `reconnect` counts a new connection
  (`connections`): calls still queued for the old one are dropped, never
  sent to the new, and the one in flight is answered first. Tests:
  `queued input and what would end its connection`. Not done: a timeout on
  the chain, and `session_break` and `session_resize` are still outside the
  order.

  How long a move waits: until the queue is answered, one shell round trip
  per queued call (milliseconds each; a 2,000-line paste with no line delay
  is 2,000 of them, a line delay above 0 keeps the queue at one call), at
  most `MOVE_WAIT_MS` (10 s). While it waits `movePending` is set: the
  status line says "Connected, moving once its input is sent…", and
  `moveRefusal` answers "Already moving once its input is sent", so a second
  press of the move key (or Open in window) does nothing and the session is
  given up once. A move ends without moving, with its reason in a banner
  (`data-move-ended`, dismissable), when the queue has not drained in time
  or the session closes meanwhile; the session stays here. A call the shell
  never answers still holds back the session's later input (no timeout on
  the chain itself, known). Tests: `queued input and what would end its
  connection`.

  With #215's paste token (#220 merged with it): a pasted line queued in
  `sendInOrder` carries its `token` as given when the call was made, so it
  reaches the shell behind earlier typed input unchanged; the core's
  refusal (`paste-refused`) is an event from the shell, so it still shows
  as the "not sent" line for a queued line. A reconnect drops the lines
  still queued for the old connection (never sent to the new one) and says
  so in its note ("N pasted lines were not sent: the connection they were
  for ended"). Tests: `a pasted line queued behind typed input keeps its
  token and its place` and the reconnect one above.

- Command window (#119, `src/lib/CommandBar.svelte`, `commandWindow.svelte.ts`,
  `[data-command-window]`). A bar under the terminals of the main window
  (not session windows: known limit) that holds a text field (several
  lines), its history and a target (`[data-command-target-option=session|
  group|shown]`, each with `data-command-target-count`; one that reaches
  nothing is dashed, says why in `[data-command-why]` and cannot be sent
  to). Opened by the moveable shortcut `command-window` (default
  Ctrl+Shift+Y; core `SHORTCUT_ACTIONS`, `keyBindings.ts`; free of the
  reserved keys, and not Ctrl+Shift+I/U/R, which webviews and GTK use) or
  the palette's "Command window"; the key again, with the keys inside it,
  closes it. Keys in the field: Enter sends, Shift+Enter a new line, Up on
  the first line and Down on the last walk the history (a recalled text is
  sent only by Enter), Escape closes and `requestKeys()` gives the keys
  back. `CommandWindow` (one per JS context, so per window; in memory, the
  last `HISTORY_LIMIT` = 100 texts, everything sent, passwords typed at a
  prompt included (the core cannot tell a session is at a password prompt
  in the middle of a session; the guide says so; in memory only, gone with
  the window), same text twice in a row once; the draft and
  history survive closing the bar) is state only. `commandText` ends the
  text in one `\n` (an empty field sends a bare Enter, not remembered).
  Sending is `App.sendCommand(text, target)`: `session` is
  `TerminalSession.sendText` (alone, group member or not); `group` is
  `GroupPaste.paste(tab, text)` (the active tab must be a member); `shown`
  is `GroupPaste.pasteShown(from, shown, text)` over the active tab of each
  pane that is connected with a terminal. Nothing fans out in the UI. The
  plan for sessions that are not the group is the core's:
  `PasteGate::plan_sessions(&[(SessionId, &str, SessionNow)], rules)` (one
  question for all as `plan_group` asks, production, a line break under the
  multi-line preference, controls, encodings; one token; no group revision;
  each session's lines are `pasted` input to that session alone, so
  `WrongKind` refuses them as group lines); shell `paste_plan_sessions
  { members: [{session, text}] }` takes each session's safety from
  `SessionNow::of`. `pasteShown` then asks once (`PasteConfirm` with
  `scope="shown"`, `[data-paste-scope=shown]`, "into n sessions shown in
  this window", over the active tab's slot), `paste_approve`, and hands
  each terminal its lines through `pasteLines(lines, delay, token, false)`
  (`group` false: `pasted` origin, no membership check, stops shared per
  token like a group's so Stop and a typed key stop every part). Its
  failures go to the `failedShown` hook; the shown target ignores a host's
  wait for the prompt (only the line delay is kept, as for a group paste);
  a failed `sendCommand` (returns false) keeps the text in the field; the
  shell dedupes a session named twice; the `command-window` action
  `yields` (`YIELDING_ACTIONS` in core, `yields` in `keyBindings.ts`): a
  user's snippet key or another moved action on Ctrl+Shift+Y wins at load
  and in `actionFor`/`chordFor`, and the command window is then keyless
  (palette only), never dropping a user's key. Failures say "Cannot paste to the sessions
  shown: ...". Because the text always ends with a line break, a send to
  two or more sessions asks under the default multi-line preference, and to
  one session never (except production). Known limits: no bar in session
  windows; "shown" is the panes' active tabs of this window only; a session
  that ends or reconnects during a paste makes the core drop the plan
  (`SessionChanged`): the remaining lines of every session are refused,
  said in each terminal. Tests: core
  `paste_gate.rs` (`a_paste_to_several_*`), shell `paste.rs`
  (`a_paste_planned_for_the_sessions_shown_*`), `CommandBar.test.ts`,
  `groupPaste.test.ts` ("a paste to the sessions shown"),
  `TerminalSession.test.ts` ("a part of a paste to the sessions shown").
  Smoke: the end of `multiSend` (shortcut, written-not-sent, this session,
  group, Up recall, shown, Escape); written, not run (the orchestrator runs it).
- Keymap and "send the next key as it is" (#101). Decision: one keymap per
  user, in the preferences file (`keymap:` chord → `{kind: send|snippet|break|
  action, ...}`); no workspace keymap (a shared file that remaps keys is one
  more thing a workspace could misuse; a later issue). Core `keymap.rs`:
  `KeyAction`, `decode_escapes` (`\r \n \t \e \a \b \f \v \0 \ \^ \xNN`, `^X`
  notation with `^?` DEL; a caret before anything else is a caret; at most
  `MAX_SEND_BYTES` = 256 bytes; the bytes must be UTF-8; empty and a lone
  backslash are errors), `typed_chunks` (cuts the decoded text so that every
  write is `paste::is_typing`: each CR, LF, CRLF, `ESC O M` and `ESC`+break
  alone) and `resolve`. `Preferences.keymap` is what the user wrote;
  `Preferences.keymap_resolved` (`chord → {chunks, problem}`) is derived in
  `normalized()`, `skip_deserializing`, never saved, and is what the
  interface acts on, so the interface holds no rule. Chords are
  `normalize_chord`'s, so only Ctrl or Alt chords and F1–F24 alone can be
  mapped (never plain letters, digits or Shift alone: no mapping can take
  over typing; Insert/Home/PageUp bare are not offered for the same reason).
  Clashes never drop an entry; `problem` says why it is not in force: a key
  in `RESERVED_KEYS`, a chord of a moved shortcut or a snippet key (the older
  bindings keep it), an unreadable string, an unknown action id. A default
  shortcut key is not a clash: the user's mapping in force wins, and
  `effective_shortcuts()` (and `chordFor(..., mapped)` in `keyBindings.ts`)
  leaves that action without a key. Load drops only what is no mapping at all
  (a value of the wrong shape, an unreadable chord, an empty text/name).
  The editor refuses reserved chords as it records them (as for shortcuts);
  the core still keeps one read from a hand-edited file, flagged.
  Interface: `App.shortcut()` asks `mappedKey(event, keymap, keymapResolved,
  reserved)` first (printed key, then position, only entries without a
  `problem`). `send` is `TerminalSession.typeKeys(chunks)`: each chunk is a
  `terminal.input(chunk, true)`, so it is typed input exactly like a key (the
  core routes it to the multi-send group, a typed key stops a paste and a
  snippet's steps, `isTyping` holds). Mapped bytes are NOT translated on
  purpose beyond what typing gets: `keys.rs::route_input` rewrites input that
  is exactly one special key's sequence for the host's terminal type (#109),
  so a mapping `\e[15~` behaves as F5 on a vt100 host; longer text is sent as
  it is. A text with a line break followed by more text (`needs_paste` in
  core: a single trailing CR, LF or CRLF is still one command) is not typed:
  `ResolvedKey.paste` holds it, `chunks` is empty, and the window calls
  `TerminalSession.pasteKeys(text)` = `pasteText(text)` (so the plan, the
  group's plan through `ongrouppaste`, the question on production; fixtures
  `conf t\nreload\n` in `paste_plan_fixtures.rs`). The decisions of the
  window are in `src/lib/keymapDispatch.ts` (`dispatchMapped`, `armedStep`,
  `stillArmed`, `typingElsewhere`), which `App.svelte` carries out and
  `keymapDispatch.test.ts` tries with real key events (the click and window
  blur cancels are two one-line handlers in `App.svelte`, covered by the
  smoke test only). Ctrl+Shift+6 is deliberately not in `RESERVED_KEYS`: its
  guide text says a binding of the user's on it wins. `snippet` goes to `sendSnippet` (the snippet path: `sendText` /
  `runSteps` through the core's gates); `break` is `sendBreakKey()` (the
  menu's `session.sendBreak()`; says "no break on this kind of session" on
  others); `action` runs the shortcut action. Only while the tab is
  connected, never from a text field outside `.xterm` (`typingElsewhere`),
  and a held key (`repeat`) sends once (swallowed, not passed on).
  "Send the next key as it is" is the shortcut action `send-next-key`
  (default Ctrl+Shift+Q, `YIELDING_ACTIONS`, free in `RESERVED_KEYS`; Q for
  quoted-insert, which is ^V/^Q in readline). `App.nextKey` holds the armed
  tab; the capture handler lets the next non-modifier key through marked
  `markRawKey(event)` (a `WeakSet`), and `TerminalSession`'s custom key
  handler returns true for a raw key before `terminalKey`, so xterm.js
  sends it (Ctrl+V is 0x16, Ctrl+C 0x03 with a selection, Ctrl+Shift+V
  0x16). Ends with that key; the arming chord again (a held, repeating one
  is swallowed, not a cancel); a click (`mousedown` capture), window blur, a
  key outside the terminal, another tab, a dialog or palette, the session
  leaving `connected`. Escape does not cancel (it may be the key to send).
  Modifier presses (`isModifierKey`) keep it armed. Hint:
  `[data-next-key-hint]` (prop `nextKeyArmed`). The Preferences editor is the
  Keymap block of `PreferencesView.svelte` (`[data-keymap]`,
  `[data-keymap-row=<chord>]`, `[data-keymap-problem]`, `[data-keymap-clash]`,
  `[data-keymap-add]`, `name=preference-new-keymap-{key,kind,text,snippet,
  action}`): kind of an entry is fixed (remove and add to change it). Known
  limits: no keymap in session windows beyond what the shortcut path already
  has; no per-host keymap; Insert/Home/End/PageUp/Down and the keypad cannot
  be mapped bare; mapped text with a line break types each break as its own
  write, so `\r` after text in a multi-send group follows the group's line
  rules. Tests: core `user_keymap.rs`, `preferences.rs` (struct literal),
  `keyBindings.test.ts` ("the keymap"), `PreferencesKeymap.test.ts`,
  `TerminalSession.test.ts` ("keymap strings and the next key as it is").
  Smoke (written, not run): in the key bindings block of `smoke.mjs`, after
  the snippet key (Ctrl+V refused in the Keymap field, F5 mapped to
  `later 0 keymap-f5-ok\r` typed once, the `keys` command receiving 0x16
  after Ctrl+Shift+Q then Ctrl+V and the hint gone, the mapping removed).

## Who ran what: steps, confirmed pastes, the day's list (#153, part 1)

Core (`crates/core/src/activity.rs`, `logging.rs`, `steps.rs`,
`paste/gate.rs`):

- `ActivityLog::new(RunStore)`: JSON lines per local day in
  `<jobs folder>/.activity/YYYY-MM-DD.jsonl` (beside the runs; dot-named so
  the run store never lists it). `steps_started` and `paste_confirmed`
  append; `day("YYYY-MM-DD")` returns `ActivityEntry`s newest first: those
  lines plus the runs of every workspace started that day (`RunStore::started_on`, which reads only run folders named for the day and skips what it cannot read).
  Entries hold the operator, what ("snippet Upgrade, steps 1 to 7", "paste
  of 12 lines to 3 sessions"), the host or session names, a digest of the
  lines, never the text. Only pastes have a digest: an HMAC-SHA-256 under a
  random per-install key in `.activity/.key` (a plain hash of a one-line
  password could be guessed offline; the key sits beside the file, so it
  protects a copied day file, not the whole folder). Steps keep none:
  `StepsPlan::digest` covers typed answers, which can be secrets. A group
  paste makes one entry per distinct text.
  The key is never replaced (linked into place, a wrong-length one means no
  digest); on unix it is 0600 in a 0700 folder (an `.activity` folder that
  exists already keeps its permissions). Digests compare only on the
  same install and only while `.key` lasts.
  A line that does not parse (a crash) is skipped. A day that is not
  `YYYY-MM-DD` is refused (it names a file).
- Session log lines: `SessionManager::log_note(id, text)` queues a raw line
  through the logger (after the unfinished device line, no timestamp, one
  line, never seen by the terminal or watchers). `LogNotes` is set by the
  logger when its file starts, only if the host's `log_actions` setting is
  on (new workspace setting, on by default: the log is already a record of
  everything the device echoed, so who ran what belongs in it; it has no
  effect while `logging` is off). Returns `false` when nothing was written.
- Steps: `StepRuns::start` writes "--- snippet Upgrade, steps 1 to 7,
  started ---" before the first line, and "--- ..., ended: every step ran
  ---" (`RunEnd::summary`, no line quoted) at the end, and appends the
  activity entry (`StepRuns::with_activity`). `StepsPlan::named` carries the
  snippet name (`Workspace::plan_snippet_steps` sets it; not in the digest).
  The gates are untouched.
- Pastes: `PasteGate::approve_noted(token, manager, Some(activity))` is the
  core entry point the interface calls on the user's yes (the shell's
  `paste_approve` now calls it): same result as `approve`, plus "--- paste
  of 12 lines confirmed ---" in each session's log and an activity entry. A
  plan that did not ask, a cancelled or refused one, and a second yes write
  nothing. The paste path of the interface needed no change (only the
  Settings panel got the `log_actions` row).
- Shell: `activity_day(day?)` command (today by default); `ActivityLog` is
  managed state, `StepRuns` is built with it.
- Tests: `tests/who_ran_what.rs` (log lines before the first line and after
  the end, off by setting, confirmed vs cancelled vs unasked pastes, list
  order, bad day, torn line), `tests/job_results.rs`.
- Known limits: a session opened by hand (no workspace host) is named
  "session N" in the list. Steps record only their start (their end is in
  the session log).

- Interface (#153 part 2): `src/lib/activity.ts` (wrapper over `activity_day`,
  types, `operatorLabel`) and `ActivityDay.svelte`, the "Today" section at the
  bottom of the Jobs side view (`JobsSideView.svelte`; shown without a
  workspace too, the list being per user). Markers: `data-activity`,
  `data-activity-entry` + `data-activity-kind`, `-who`, `-hosts`, `-outcome`,
  `-empty`, `-error`, `data-activity-refresh`, and `data-activity-answers` on the section (how many answers were shown: the smoke test's proof that Refresh asked, since Tauri's `invoke` is read-only and cannot be wrapped). Fetched on mount, on
  `liveJobs.revision`, by Refresh, when the window gets focus, when it
  becomes visible and when the date changes while open (checked every
  minute); no event announces steps or pastes. Answers are numbered and
  an older one landing late is dropped; the loading line shows only while
  there is no error.
  Tests: `ActivityDay.test.ts`; smoke: the Jobs side view step lists the
  three runs with `user@computer` and proves Refresh asks again through `data-activity-answers`. Known limit: today
  only; no day picker, runs do not open from the list (the Past runs list
  does that).
