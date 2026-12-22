New

- **Send break** works over SSH and raw TCP to a console server: set the
  host's new **Break sequence** (`break_sequence`) to what the console
  server takes for a break, such as `~b`, and the menu and a key mapped to
  Break type it. As the workspace may be written by others, the app shows
  the text and asks before it first types it, and never sends one that runs
  a guarded command [136].
