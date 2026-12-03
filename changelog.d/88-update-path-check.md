For contributors

- The installer check in Windows Sandbox can now also check the update path: with `--update`, an installed older copy, built with a throwaway test key, updates itself over https from a server inside the sandbox, and an older signed installer offered under a higher version number is refused. `npm run test:update:build` makes the builds. The releasing guide also says what happens to installed copies if the updater's key is lost [88].
