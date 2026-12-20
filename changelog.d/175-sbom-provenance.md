New

- Each release now carries CycloneDX bills of materials (the Rust crates of
  the app and of `enodix-cli` for each platform, and the npm packages of the
  interface), and GitHub attests where every release file was built: check a
  download with `gh attestation verify` (the install guide's "Verify a
  download") [175].

For contributors

- `rust-toolchain.toml` pins the Rust that CI, the release workflow and
  local builds use (1.100.1, the stable release CI used until now); moving
  to a newer Rust is a pull request of its own [175].
- The release workflow restores no cache (Rust's `target/`, npm's), checks
  the files against `SHA256SUMS.txt` before it publishes them, and attests
  and publishes only from a tag push, never from a run by hand [175].
