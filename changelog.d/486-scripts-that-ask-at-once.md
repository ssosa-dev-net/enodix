Fixed

- A script job that asks for a login, a secret, tunnels or an open session in
  the moment it starts is no longer refused, and no longer shown as a program
  that used a stolen token. The app now waits until it knows the job's
  processes before it answers [486].
