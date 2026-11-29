Fixed

- Two tests that failed at random on a loaded machine no longer do: the
  unreachable update server one (its "closed" port could be taken by another
  test) and the burst of file changes one. Every test's closed port now comes
  from one place that keeps it from being taken [186].
