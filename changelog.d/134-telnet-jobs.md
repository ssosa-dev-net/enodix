New

- Snippet jobs and config backups run on telnet hosts, directly or through
  their SSH jump hosts, when the host answers its login from its credential
  profile (Answer the login on): the job logs in with the stored answers,
  then enters privileged mode, turns paging off and sends its lines as over
  SSH. Pre-flight marks such hosts "telnet (unencrypted)", and leaves out a
  telnet host without Answer the login, since a job cannot type a login.
  Serial consoles are still left out [134].
