Fixed

- A job, a config backup, a snippet's steps and a paste that waits for the
  prompt no longer stop on an IOS-XE console when a log message follows the
  prompt: the device ends the message's line only later, and the app now sees
  the prompt behind it all the same [513].
