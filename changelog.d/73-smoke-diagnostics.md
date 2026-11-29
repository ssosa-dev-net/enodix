For contributors

- The smoke test keeps a picture of every window and what each showed (open
  dialogs and menus) when a step fails, and waits for a dialog to be gone
  before the next click, which made it fail now and then; the watch on the
  app's connections no longer fails on the test's own DevTools client whose
  end had already closed [73].
