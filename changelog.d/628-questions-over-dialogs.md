Fixed

- A question that opens over another dialog lies on top of it, Escape answers
  that question alone, and the keyboard goes back to where it was. Closing the
  window could ask behind the question or form that was open, and Escape could
  close the form with what was typed in it [628].
- A dialog opened by a key on a host, such as F2 or Delete, takes the keyboard,
  and so do the login form, dialogs that start with a list and the panels of
  the TFTP, SFTP and FTP servers. Before, Enter after Delete connected to the
  host instead [628].
- A login form that appears late, when the keyboard is already in a dialog or
  a field, leaves it there. The rest of a master password could be typed
  into it [628].
- A question in a terminal that comes while a dialog is open, such as a
  device's login or a host key, leaves the keyboard to the dialog. The rest of
  a master password could go to the device [628].
- A session that opens while a question is on screen leaves the keyboard to
  the question. **Delete folder**, and the question before many hosts are opened
  at once, start on Cancel if you clicked or typed elsewhere before they
  appeared. So does **Delete folder** when it asks again because the folder
  changed meanwhile [628].
- A key that is still held after it closed a dialog does nothing more. A held
  Escape could close the form under a question as well [628].
- After a wrong master password the keyboard is still in its field [628].
- Shortcuts wait while the app asks about unsaved changes, the name of a layout
  or the master password. Escape in the palette gives the keyboard back to the
  terminal or view it was opened from [628].
