For contributors

- The tests that counted on how fast the computer is now wait for what they
  test. `npm run stress` repeats the tests beside a running build and lists
  those that failed; the Nightly workflow does so every night, on Linux and
  Windows. `CONTRIBUTING.md` has the rules for new tests [255].
