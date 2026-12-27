# Multi-send

Multi-send lets you type once and have the same keystrokes reach several
terminals. It is meant for the moment you need the same few commands on a
handful of devices and want to watch each one answer. For many devices, or
output you want to keep and compare, use a job instead (see [Jobs](jobs.md)).

![Four terminals in multi-send after the same command](../images/multi-send.png)

## Join the group

There is one multi-send group for the whole app. Add a terminal to it:

- in the session menu, **Join the multi-send group**, or press
  Ctrl+Shift+M with the terminal active;
- with the group button in a pane's tab bar (**Add this pane's tabs to the
  multi-send group**, or in the pane's "…" menu **Add this pane's tabs to
  multi-send**), which adds every session tab of the pane at once.

A local shell never joins: the session menu does not offer it, and adding a
pane's tabs leaves it out.

A member shows **MULTI** on its tab, a dashed outline around the tab, a line
under its header and a **Multi-send** marker with the size of the group. Its
terminal has a dashed frame in the multi-send colour. A production member
always has the red frame round its pane as well, with the dashed one inside. While a member is
connecting or disconnected the marker says **not receiving**.

The status line at the foot of every window says **Multi-send: n sessions, m
production** while a group exists, whichever window each member is in. Click
it for the list: each member by name with its state (connected, connecting,
disconnected), a **Production** mark where it applies, **Leave** for each
and **End group**. When the group holds a production host, the status line
item turns red and the terminal you are typing in says so at the top of its
frame.

A member never gets half a line. If it connects (an automatic reconnect, a
slow login) or joins while a line is being typed, it receives nothing until
the next line starts: after Enter or Ctrl-C, or after a pause of three
seconds with nothing typed. Until then its header says **waiting for the
next line**. Without this, `no ip route ...` could reach it as
`ip route ...`.

New connections and duplicated sessions start outside the group. A member
that moves to a window of its own stays a member; the group spans windows.

## Type once

What you type in any member reaches every connected member, in the order they
joined. Keys, Enter and Ctrl+C all go to each device.

Pastes and snippets are planned once for the whole group:

- a line with no line break goes straight to every member: it runs nothing;
- a paste with a line break anywhere asks once, over the pane you pasted
  in, with two or more members, so `reload` and its Enter never reaches
  twelve unmarked switches unasked (turn that off with **Ask before pasting
  more than one line** in Preferences). With a production member it always
  asks. The card lists the members, the text, the number of lines and any
  member's line delay; **Paste** sends it to all of them, **Cancel** to none.
  Control characters ask too and are shown as marks, as for one session;
- a snippet is filled from each member's own host, and the card shows a
  member's text when it differs from the others. See [Snippets](snippets.md).
  A snippet with steps is not sent to the group: it runs on one session at a
  time, so take the tab out of the group to run it.

Each member is sent the lines at its own pace, so one can have them all while
another is still being sent them. Until every member has them, a key typed in
**any** member, in any window, is **Stop** for all: no member gets another line,
and the key goes to no device. If the terminal you typed in had all its lines,
it says so: "key not sent: it stopped a paste still being sent". The next key
is typing again. This holds for a paste of several lines; one line goes out
at once and leaves nothing to stop. A key typed in a member also stops a paste
of several lines that is still going to another member alone, where it would
land between the lines.

If any member is a production host, the card says the group includes
production devices, and **Cancel** has the focus. A group paste is sent to
the members as they are when you press **Paste**: if someone joins or leaves,
a member closes, or the group ends while the card is open, the card closes,
nothing is sent and a message says so. Paste again.

## Write first, then send: the command window

Typed keys reach every member as they are typed, mistakes included. The
command window is the other way: press Ctrl+Shift+Y (or choose **Command
window** in the palette, Ctrl+K) and a bar opens under the terminals with a
field. Write a line, or several, and correct it there; **nothing is sent until
Enter**. Shift+Enter starts a new line in the field. Up (on the first line)
and Down (on the last) walk what you sent before in this window, and a line
recalled is sent only when you press Enter again. Escape closes the bar and
hands the keys back to the terminal; what you wrote and the history stay
until the window closes (about the last hundred lines, in memory only, never
saved). The history records everything you send, including a password or an
enable secret typed at a prompt, and Up recalls it in clear text: type those
in the terminal, not in the command window, or close the window afterwards.

The bar says where Enter sends the text:

- **This session**: the session that is active, alone, even if it is a member
  of the group;
- **Multi-send group**: every connected member, from the active session,
  which has to be a member;
- **Shown here**: the sessions this window shows, one per pane (the active tab
  of each), with no group needed. Sessions in a session window or in a tab
  that is not on screen are not reached.

Each target shows how many sessions it reaches, and one that reaches none
says why and cannot be sent to. Every send is a paste: the text goes out one
line at a time, ends with its line break, and the same questions apply as for
any paste. A paste to the group or to the sessions shown asks once (a card
that lists the sessions) when any of them is a production host, when the text
holds control characters, and for a line break unless you turned **Ask before
pasting more than one line** off; a line sent to one session asks only on a
production host. The bar with **Stop** appears for a paste of several lines,
and Stop, or a key typed in the terminal of any session the paste went to,
also one that has all its lines, stops every session's part, in every window.

## Production devices

Adding a production host to the group asks first. The card is headed **Add
the production session mad-core-1 to the multi-send group?** (or **Add 3
sessions…** when you add a pane) and warns that what you type in any member
then reaches those production devices too. It lists them. **Cancel** has the
focus, so Enter by reflex does not join. **Add to group** joins them.

If you cancel while adding a pane, none of its tabs join.

## Leave the group

- **Leave the multi-send group** in the session menu, or Ctrl+Shift+M again,
  takes the terminal out.
- **Leave** in the status line's list takes out any member, in any window.
- **End the multi-send group** in a member's session menu, or **End group**
  in the status line's list, removes everyone.
- Closing a member's tab takes it out. A member that leaves or closes while a
  group paste is going out gets no more lines of it.

## What is and is not sent

Sent to every member: the keys you type, and pastes and snippets (after the
question above, when there is one).

Not sent: anything a terminal produces on its own. A terminal's answers to
its device (cursor position and the like) and mouse actions depend on that
terminal's own screen, so each stays with its terminal. A paste you start in
a tab that is not a member stays with that tab, even if the tab joins while
its card is open.

## Limits

- Typed keys never ask, even with a production host in the group. The
  question is asked when a production host joins and for pastes with a
  line break. The status line and the frame say who is in the group and
  whether it holds production; read them before you type.
- Members are not synchronised. Each device answers at its own pace, and a
  command that behaves differently on two platforms behaves differently.
- A member that is connecting or disconnected receives nothing, and what it
  missed is not replayed. One that connects mid-line waits for the next line.
  A group of one member never waits: its input is one session's alone. After
  a pause of three seconds a line is over: if you stop in the middle of a
  command for longer than that, a member that connected meanwhile gets the
  rest. The tab you type in can itself be the one that waits: its keys reach
  its device from the next line.
- View tabs (Jobs, Files, Preferences and the like) never join.
