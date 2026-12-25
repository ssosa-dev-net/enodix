Fixed

- A schedule no longer sends a wrong password again and again to devices that
  drop the connection instead of refusing it. When two devices took a
  credential profile's password in the last run and hung up or did not answer,
  and none accepted it, the next runs log in to no device with that profile,
  as after a refused password: until you change the profile, or run the job
  yourself and a device accepts the password [622].
- After you cancel a job, none of its devices is sent a password any more. One
  that waited for another one's login could still be sent it once [622].
- A device of a job that waits for another one's login says so, and which one:
  "waits for r1 to accept the same password". It showed only "Connecting", for
  up to 30 seconds [622].
- A job over telnet or serial consoles no longer leaves hosts out when the
  devices log a message right after their first prompt, such as the one for the
  login itself. Their password was accepted, but the job took it that they had
  not answered, and after two of them the others showed as **Not tried** [622].
