For contributors

- `npm run measure` measures the release build under load on a generated
  workspace: the Hosts view (start, a filter that shows every host, each
  keystroke in the filter, scrolling, the page memory after seven filter
  changes) and the terminal (throughput with and without highlighting,
  twenty panes streaming at once, a scrollback of 100,000 lines). It keeps
  the figures with their spread and the machine's load, and compares them
  with another build measured in turns alongside (`--against`) or with a
  recorded baseline when the machine is quiet; a figure counts as worse
  only beyond its margin and outside the runs' spread [80].
