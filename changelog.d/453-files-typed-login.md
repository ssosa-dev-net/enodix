Security

- The Files tab asks before it sends a password you typed to a host whose
  address changed since, with the question a terminal shows. **Reconnect**
  sent it to the new address without asking [453].
- A password you typed in the Files tab is not sent again once the device
  may have refused it, also when the device then let you in with another
  answer (a passcode, a new password), or a transfer over SCP was refused:
  the tab asks for it again. Before, every Reconnect and every SCP transfer
  sent it again, a failed attempt each time that could lock the account.
  The interface no longer keeps the password; the core does, until the tab
  closes or the vault locks [453].

Fixed

- Two windows with a Files tab on the same device with SCP only: transfers
  left waiting when a connection failed go on over the other window's tab
  once one of the two closes. They waited until another file was added
  [453].
