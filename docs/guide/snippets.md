# Snippets

A snippet is a named piece of command text you send to a terminal with one
click. Write `show interface {{interface}}` once and the app fills in the
host's own details, or asks you for what it does not know. Snippets live in
the workspace, so the whole team shares them.

![The Snippets view and the question for a value the host does not have](../images/snippet.png)

## Send a snippet to a terminal

1. Open a session and make sure its pane is the active one.
2. Open the **Snippets** view (Ctrl+Shift+S). The line under the filter says
   where a click will go: **Click to send to** the session's name.
3. Click a snippet.

Each line of the snippet is sent as a line of its own, as if you had pasted
it. So the same rules apply: a snippet of more than one line asks first if
you keep **Ask before pasting more than one line** on in Settings, and
always asks on a production host, even for one line. See [paste safety](sessions.md#paste-safety).
A host's **Paste line delay (ms)** spaces the lines out.

The first time a snippet goes to a shell on this computer (a local shell tab),
the app shows its text and asks, as it runs there as you: **Run here** counts
until the snippet changes, and is listed in
[Settings → Approvals on this computer](sessions.md#taking-an-approval-back).

You can also press Ctrl+K and start with `>`: `>interface errors` lists the
snippets that match, and Enter sends the highlighted one.

The filter in the Snippets view and the palette's `>` search take the same
words: every word has to appear in the snippet's name, group or text, in any
case.

If the active tab is a member of a [multi-send](multi-send.md) group, the
snippet goes to the whole group, and the view says so. If your last-used
terminal is in a window of its own, snippets go there.

## Variables

Write a variable between double braces: `{{name}}`. Names are matched
ignoring case and the blanks inside the braces, so `{{ Site }}` and
`{{site}}` are the same.

The host fills these from its own fields:

- `name`, `address`, `platform` and `tags` (including tags inherited from
  folders, comma-separated);
- `vendor`, `model`, `serial_number`, `site`, `building`, `room`, `rack`,
  `rack_unit`, `role` and `description`;
- each custom field, as `custom.<key>` (`{{custom.circuit}}`) and also as
  plain `<key>` unless a built-in field has that name.

A field the host leaves empty counts as unknown. A value is inserted as it
is; it is never read for variables of its own. Braces that do not make a
variable, such as an unclosed `{{`, stay as written. A snippet longer than
16 MB once its values are filled in is not sent; a job leaves out the hosts
whose values make it so long, with the reason. A job's snippet that takes more
than 512 MB for all of its hosts is not sent to any.

### When the host has no value

Any variable the host cannot fill is asked for. A small card over the
terminal, headed **Send** and the snippet's name, lists the missing names;
fill them in and press **Send**, or **Cancel**. Escape cancels too. A
quick connection has no host fields, so every variable is asked.

Sent to a multi-send group, each member fills the snippet from its own host,
and the values some member lacks are asked once for all of them.

## Snippets with steps: wait for the device

A plain snippet is typed in one go. Some work has to wait for the device: a
`copy` that asks for a file name and `[confirm]`, a command that must end
before the next one starts, a change that should stop at the first
`% Invalid input`. A snippet with **steps** does that, on the session in
front of you, over SSH, telnet or a serial console alike.

![The Snippets view, with a snippet marked Steps](../images/snippet-steps.png)

Steps are written in the snippet's editor tab (see "Write and edit
snippets" below) or in `_snippets.yaml`; the file looks like this:

```yaml
Save the configuration:
  group: Changes
  timeout: 60                    # seconds each wait may take (default 30)
  answer:                        # whenever this shows, send that line
    "Destination filename": ""   # empty: just Enter
    "[confirm]": ""
  stop:                          # whenever one of these shows, stop
    - "% Invalid input"
    - "% Incomplete command"
  steps:
    - copy running-config startup-config      # send, then wait for the prompt
    - send: reload in {{minutes}}
      wait: /Proceed with reload\?/           # wait for this instead
      timeout: 10
    - send: "y"
      wait: none                               # do not wait
    - wait: prompt                             # only wait
```

- **A step** is a line to send. By default it then waits for the device's
  prompt: the **Prompt pattern** of the host's platform, or for a host
  without one (and quick connections) any word ending in `>`, `#`, `$` or
  `%` at the end of the line, except a copy's progress: a figure such as
  `50%` and a bar of `#` are not taken for it. The prompt counts once the device has
  answered and stays quiet at it for a moment. When a log message hides the
  prompt, the step presses Enter once, after 3 quiet seconds, to see it again
  (see [Jobs](jobs.md#log-messages-on-a-console)); a step with a **timeout** of
  3 seconds or less ends before that. `wait:` can name a pattern
  of its own instead, or `none`; a step with only `wait:` sends nothing
  and waits for output that comes after the last line sent.
- **answer** maps a question to the line that answers it. Whenever one shows
  while a step waits, its line is sent, and the step goes on waiting. The
  answer to a question about a password, a token or another secret is sent
  only while the device waits at that question, not when the words show in
  other output, so its pattern must match within the last line.
- **stop** lists patterns that end the run as soon as one shows, before
  anything more is sent. The run says at which step it stopped, after which
  line, and the line of output that matched.
- **timeout** is how long each wait may take, in seconds; a step can have
  its own. A wait that runs out stops the run.
- A **pager** (`--More--`) is answered with a space for the next page, when the
  line is the platform's pager and nothing else. The preview says so. In a
  terminal this needs a built-in platform, or one you approved on this
  computer.
- **Patterns** are plain text, matched as written (case counts). Write one
  between slashes for a regular expression: `/Proceed.*\?/`. They are
  looked for in what the device showed since the line was sent, not in the
  echo of the line itself.
- **Variables** in the lines sent and the answers are filled as in any
  snippet; what the host does not have is asked first.

### Keep a value, run a step only if

A step can **keep** a value from what the device showed while it waited,
for `{{name}}` in the lines of the steps after it. And a step can run only
**if**, or **unless**, a pattern showed in the last output:

```yaml
Save if changed:
  steps:
    - send: show version
      capture:                              # name: pattern
        version: /Version (\S+),/
    - send: show archive config differences
    - send: write memory
      unless: "!No changes were found"      # only if that did not show
    - send: send log Saved on {{version}}
```

- **capture** maps names to patterns. A pattern's first group (the part in
  brackets) is the value; without a group, the whole match. Blanks around
  it are dropped. It is looked for in what the device showed during that
  step's wait, from after the line's echo to where the wait ended. A
  step that waits for nothing cannot keep a value.
- If the pattern does not show, the run stops there: nothing more is sent.
- A kept value is never asked for. Only the lines of later steps can use
  it, not the answers, nor the line of the step that keeps it.
- **if** and **unless** look at the **last output**: what the device showed
  during the last step that ran and waited for something. A step skipped,
  or a step that waits for nothing, leaves it as it was. The first step
  cannot have a condition, nor a step after only steps that wait for
  nothing; a step has one or the other, not both.
- For a regular expression across lines, start it with `(?m)` (`^` and `$`
  then match at each line) or `(?s)` (`.` then matches a line break).
  A pattern is at most 1,024 characters.
- The preview shows each condition, each value kept, and the lines with
  their `{{name}}` still in them, saying which names are kept from the
  device. A change to any of them after the preview stops the run, as any
  change does.

A kept value comes from the device, so the app does not trust it. It may
hold only letters and digits (ASCII) and `. _ : / @ + , = -`: enough for a
version, an interface, an address or a file name, and nothing that can
change what a line does. The run stops, and nothing more is sent, when the
value:

- holds anything else: a blank (a new word), `|` `;` `&` `$` `(` `)`,
  quotes, `\`, `<` `>`, `!`, `?` (the help key on most devices), a line
  break, a tab or another control character, or a letter outside ASCII;
- starts with `-`, which a command would take as an option;
- is longer than 256 characters;
- or would change which command that can take a device down (`reload`,
  `write erase`) the line runs: one more, another, or none where the line
  as previewed (and confirmed) had one.

The value is never cut or cleaned to make it fit: what goes to the device is
the value as kept, or nothing. The bar under the terminal says which step
was skipped and what was kept.

Within those characters, a kept value fills its place in the line as it
is: it can still be any word, an address or a URL such as
`ftp://192.0.2.9/image.bin`, whatever the device printed there. So write
patterns narrowly, anchored to a label you know, such as
`/(?m)^Cisco IOS Software.*Version ([\w.]+),/` rather than `/Version (\S+)/`,
and keep values from your own devices' output rather than from text a
neighbour or a user controls (an LLDP system name, a description).

Click the snippet as any other. You first see what it will do, step by step,
and **Run** it (the same rule as a paste: asked unless you turned **Ask
before pasting more than one line** off, and always on a production host).
Steps that send a command able to take a device down (`reload`, `write
erase`) ask first on a production host, and elsewhere when **Ask before a
line that can take a device down** is on in Settings (it is by default);
the question names the line (see [commands that take a device
down](sessions.md#commands-that-take-a-device-down)).
While it runs, a bar under the terminal shows the step and what it waits
for, with **Stop**. **Typing in the terminal also stops it**, and the key you
typed is not sent, so you can always take over. So does a paste (or a
snippet without steps, or a multi-send paste): none of that paste is sent to
the session, not only its first line, and the bar says so. What you type
next, and the next paste, go through as usual. When it ends, the bar says
how: done, or where and why it stopped. Nothing is ever retried.

If a line or answer of the steps holds a character the host's `encoding`
cannot hold (it would be sent as `?`, the help key), the steps do not run
and nothing is sent; the window names the characters by their Unicode code.

A line or answer of the steps, and every value filled into one (a host's
variable, a CSV column, what you answer when asked), may not hold a control
character: Ctrl-U, a backspace, DEL, Escape, a tab, or an invisible or
text-reordering character. The device acts on these rather than showing
them (`show clock`, Ctrl-U, `reload` runs `reload`), so the line it runs
would not be the one you previewed and the guard checked. Steps that hold
one cannot be saved; a value that holds one keeps the steps from running on
that host, and the message names the variable and the character (`^U
(U+0015)`), never the value. A job leaves that host out, `enodix-cli run`
too, whatever switch it is given.

Steps do not start while text that a script typed without Enter stands on the
session's line, as the first line would join it: press Ctrl+C or Enter in the
session first. A key a script sent to a pager counts as such text too (the
`q` that ends `--More--`), as the app cannot tell that the device took it; the
space for the next page does not.

A snippet has at most 1,000 patterns in its steps, and a workspace 5,000.

Steps run on one session at a time. They are not sent to a
[multi-send](multi-send.md) group (take the tab out of the group to run
them). A job runs them on each of its hosts, one session per host: see
[Jobs](jobs.md#snippets-with-steps).

### Record the steps from a session

Rather than write steps, you can do the work once by hand and keep it.

1. In a connected session, open the session's menu (the "…" in its header,
   or the tab's context menu) and choose **Record…**. The header shows a red
   **Recording** mark with **Stop** and **Discard**.
2. Work as usual: type your commands, answer the device's questions. Pastes
   and snippets without steps you send are recorded as their lines.
   Recording only watches: it never changes what is sent.
3. Press **Stop**. A snippet tab opens with a new snippet whose steps are
   what you did, unsaved. Check them, give the snippet a name and **Save**
   it. Nothing is written until you save; **Discard**, or closing the tab
   unsaved, keeps nothing.

How the steps are made:

- Each line you send with Enter at a prompt is a step that sends it.
- Each step waits for the prompt the device showed after it. When the host
  has a platform and its prompt pattern fits, the step waits for the
  prompt; otherwise it waits for that very line, as an anchored pattern
  such as `/(?m)^r1\#[ \t]*$/`. That names the device: loosen it in the
  editor (to **prompt**, say) before you run the snippet on other hosts.
- A line you type at a question in the middle of a command (`[confirm]`,
  `Destination filename [startup-config]?`, `Password:`) is an answer to
  that question, not a step. A question is a line that ends with `?` or
  `:`, or holds `[confirm]`, `(y/n)` or `[yes/no]`. Answers belong to the
  whole snippet: they are given whenever their question shows, so only
  the first answer to a question is kept; the draft says when a second,
  different one was dropped.
- **Passwords are never recorded.** What you type at a password or secret
  question (the platform's password patterns, and questions that mention a
  password, passphrase, secret, PIN, token or code), and anything the
  device does not echo back, is recorded as a variable such as
  `{{password}}` or `{{secret}}`, never the text. When the app cannot tell,
  it takes the line as secret. A line the device echoes as asterisks, a
  line typed before the device showed its prompt, and a password the app
  echoes for a telnet device (local echo) count as not echoed.
- **Secrets inside a line are masked too.** In a command such as
  `username admin secret …`, `enable secret …`, `snmp-server community …`,
  `pre-shared-key …`, `key-string …`, `authentication-key …` or
  `… md5 …`, the value after the keyword becomes `{{secret}}`
  (`{{secret_2}}` and so on), whether typed, pasted, recalled from history
  or sent by a snippet. After `password`, `passwd`, `secret` or
  `psksecret` everything to the end of the line is masked (but the type
  words before the value, and `role` or `privilege` after it), as are
  values such as `password=…` and `secret=…` (on a RouterOS
  `/snmp community` or `/ppp secret` line, `name=…` too) and the word
  after `-p` or `--password` (attached to it for `mysql` and `sshpass`:
  `-pvalue`), a secret that only the mode or menu you entered tells (the
  `set name` of a FortiOS SNMP community), and the lines of a pasted key or
  certificate; the lines you type at a
  `>` continuation prompt after such a line are masked whole, until the
  device's prompt comes back. The draft
  lists each step masked this way: check
  it, since a value after a word the app does not know is kept as typed. You are asked for those variables, hidden,
  when the snippet runs. What you typed is kept only in memory while it
  records, and wiped when the recording stops or is discarded.
- A line edited with Tab completion or the arrow keys is recorded as the
  device showed it.

Limits of recording:

- It starts at the prompt you are at: the first line you type is always a
  step.
- In a [multi-send](multi-send.md) group, a recording keeps only what you
  type in its own tab, not what other members' typing sends to it.
- The lines a snippet's steps send are not recorded, and a reconnect ends
  the recording (it is discarded, and the terminal says so).
- Recording is offered in the main window, with a workspace open; a session
  being recorded cannot move to another window.
- A command you type with `{{` and `}}` in it reads as a variable in the
  recorded step.

## Pin snippets to a button bar

The few commands you use all day can sit in a row of buttons under the
terminals. A host, a folder or a platform **pins** snippets by name, and the
bar shows the pins of the session you are in:

```yaml
# a host file, or a folder's _folder.yaml
buttons: [Show version, Interface errors]
```

```yaml
# _buttons.yaml at the workspace root: pins for a platform
eos: [Show version, Interface errors]
ios: Show version
```

Pins live in the workspace, so a team shares them. The bar lists the host's
own pins first, then those of its folder and the folders above, then its
platform's; a name already listed is not listed twice. The platform is
matched by its name, ignoring case.

A button shows the snippet's name; hover for its first line, or the number of
steps. A click sends the snippet exactly as a key bound to it does: text goes
through the paste path (with its confirmations and line delay), a snippet
with steps asks to run them and a production host asks first, and in the
multi-send group it goes to every member. A pin naming no snippet stays on
the bar, dimmed, and says so when you hover it. A mouse click leaves the keyboard in the
terminal, and after a click (or a key press on a focused button) the
terminal has the keys back. The bar spans the window, above the status line,
and follows the active pane. The Tab key reaches the buttons.

**Hide** (the arrow at the bar's right end) folds the bar away in that window
only (the main window remembers it across restarts; a session window, for as
long as it is open); a **Buttons** strip brings it back. With no pins there is no bar.

## Run a snippet as a job

Sending to a terminal is interactive: you see the output, and a prompt can
wait for you. To run the same snippet on many devices at once, with the
output kept per device, use **Run snippet…** on a folder, a saved filter or
a host (the tree's context menu or its details sheet). That is a job: see
[Jobs](jobs.md). A job asks for missing variable values on its own tab
before it starts, and nothing is asked mid-run.

## Write and edit snippets

In the Snippets view, **New snippet** opens the editor in a tab (so does
**New snippet** in the palette). The pencil beside a snippet edits it, and
the bin deletes it.

The editor has:

- **Name**, unique in the workspace (case is ignored);
- **Group**, optional. The view lists snippets under their group, and the
  field suggests the groups that already exist;
- **Text**, with line numbers and no wrapping, so long commands stay one
  line;
- a **Variables** list beside the text, showing the variables it finds as
  you type, and a short **How variables work** note.

If the snippet changes on disk while you edit it (a `git pull`, say), the
editor shows both versions and saves nothing until you choose **Keep mine**
or **Take theirs** (see [Inventory](inventory.md#edit-files-by-hand-and-keep-them-in-git)).

A snippet with text can become a snippet with steps: **Run as steps
instead** turns each line of the text into a step (a blank line becomes a
step that sends just Enter; blank lines at the end are dropped). A snippet with steps shows
its steps in place of the text:

- **Add step**, **Up**, **Down** and **Remove** change the list. Each step has
  what to **Send** (a line, just Enter, or nothing: it only waits), what it
  **waits for** (the
  prompt, a pattern, or nothing), when it **runs** (always, or if or unless
  the last output showed a pattern), its own **Timeout**, and the values it
  **keeps** from the device's output.
- **Answers** (a question and the line that answers it), **Stop at**
  patterns and the snippet's **Timeout** are below the steps.
- The editor checks the steps as you type, with the same rules that refuse
  them when the snippet is run, and shows each problem beside its field: a
  pattern that is not a valid regular expression, a `{{name}}` used before
  a step keeps it, a step that neither sends nor waits, a timeout out of
  range. **Save** stays off while any problem is left.
- An answer is stored as written in the file, so never write a password in
  one. Write a variable such as `{{password}}`: you are asked for it, hidden
  as you type, when the steps run, and it is never saved.
- Running the steps is unchanged: from the Snippets view, a button or a job,
  you still see what they will do first, and always on production hosts you
  are asked to confirm. The editor cannot run them.
- Unsaved edits to steps count like any unsaved change: closing the tab,
  quitting, opening another workspace or a layout asks first.

**Save** (or Ctrl+S) writes the snippet to the workspace. Closing the tab
with unsaved changes asks first. A snippet needs a name and some text or
steps. Saving changes only that snippet's lines of `_snippets.yaml`: the
other snippets and the file's comments stay as they are, and if a comment
would go, the app asks first
([Comments](inventory.md#comments-and-keys-the-app-does-not-know)).

Snippets are stored in `_snippets.yaml` at the workspace root. You can edit
the file by hand, too:

```yaml
Show version: show version
Interface errors:
  group: Diagnostics
  text: |
    show interface {{interface}}
    show interface {{interface}} counters errors
```

A snippet written badly is left out and reported as a problem on the file.

## Limits

- A snippet goes to a connected session. With no open session the view says
  so and the snippets cannot be clicked.
- Plain snippets are sent line by line and the app does not wait for the
  device's prompt between lines. For a device that drops fast input, set a
  **Paste line delay (ms)** on the host, or give the snippet steps.
- Variables are plain text substitution. Steps can keep a value and run a
  step if or unless a pattern showed, but there is no loop, no jump to
  another step and no condition on a kept value.
- Steps wait for the prompt, so a device that pages long output
  (`--More--`) waits there: start with `terminal length 0` (or your
  platform's command) as a step.
- With no platform on the host, the prompt is any word ending in `>`, `#`,
  `$` or `%` (a progress figure such as `50%` and a bar of `#` aside), so
  another line that ends like one and pauses, such as `Progress: 50 %` or
  a table row ending in `#`, is taken for the prompt. Set the host's
  platform for a precise prompt, or give the step a pattern of its own to
  wait for. A prompt ending in `%` with no letter in it (`~%`) is not
  taken for one either; set the platform for it.
- If the snippet, its answers or the host change between the confirmation
  and the run, nothing is sent: look at the steps again.
- A run's events go to the window showing the session, so the session
  cannot move to another window while steps run on it.
- Names of variables in jobs that look like secrets (password, token,
  community) are asked at each run and not saved with a saved job.
