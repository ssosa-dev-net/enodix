Security

- curve25519-dalek, which the SSH library uses for Ed25519, is updated to
  5.1.0 (RUSTSEC-2026-0620: its AVX-512 backend could compute a scalar
  multiplication wrongly). No build of the app turns that backend on, so
  no release was affected; the update keeps it so [98].
