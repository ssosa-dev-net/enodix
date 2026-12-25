For contributors

- The smoke test is a row of areas in `scripts/smoke/`, and each runs alone by
  its name (`SMOKE_ONLY=<area>`). On a pull request CI builds the app once and
  runs three groups of areas side by side, so a failure in one no longer hides
  the others; on `main` it runs everything in one row, and every night each
  area by itself [499].
- A new push to `main` no longer cancels the CI run of the commit before it
  [490].
- The smoke test prints which WebView2 it ran with, and watches the app's
  connections for 15 seconds after the step that crashes a window [447].
