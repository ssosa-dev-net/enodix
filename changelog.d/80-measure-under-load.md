For contributors

- `npm run measure` measures the release build under load on a generated
  workspace: the Hosts view (start, a filter that shows every host, each
  keystroke in the filter, scrolling, the page memory after seven filter
  changes) and the terminal (throughput with and without highlighting,
  twenty panes streaming at once, a scrollback of 100,000 lines). It keeps
  the figures and fails when one is worse than the recorded baseline beyond
  its margin [80].
