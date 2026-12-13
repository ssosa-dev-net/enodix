For contributors

- The workspace tests run with cargo-nextest (`npm test` is now `cargo nextest run --workspace`, and CI and `npm run test:linux` use it too): 92 s instead of 625 s on a development machine. Install it with `cargo install cargo-nextest --locked` [372].
