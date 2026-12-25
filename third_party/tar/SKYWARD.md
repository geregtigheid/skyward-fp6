# tar 0.4.46 with length-framed PAX records (Skyward FP6)

A local copy of the `tar` crate, used through `[patch.crates-io]` in the
workspace's `Cargo.toml` in place of the crates.io release.

## Origin

- crate: `tar` 0.4.46 from crates.io, file `tar-0.4.46.crate`,
  SHA-256 `3f6221d9a6003c78398e3b239969f352578258df48c8eb051caadae0015bc840`
  (the checksum `Cargo.lock` recorded for it); published from
  composefs/tar-rs commit `fc459c149f83bf4daceaa52e17d351989002e1a9`
  (`.cargo_vcs_info.json`).
- licence: MIT OR Apache-2.0, unchanged (`LICENSE-MIT`, `LICENSE-APACHE`).
- `src/` is the crate's own, but for `src/pax.rs`.

## Changes

1. `src/pax.rs`, `PaxExtensions`: records are read by their leading decimal
   length, as POSIX frames them (`"%d %s=%s\n"`), instead of splitting the
   body at each newline. The logic is that of composefs/tar-rs PR #476
   ("pax: Parse extended header records by their length prefix", open,
   not merged when this copy was made), reviewed line by line. The blob of
   `src/pax.rs` in the crate is the PR's base (`c62e5f47`).
   - Why: a binary value holding `0x0a`, as an FP6 folder's
     `security.sehash` or `user.inode_cache` does, made tar 0.4.46 report
     "malformed pax extension", and let a value carry a record of its own
     (`path`, `linkpath`) that tar then took for the entry's.
2. `src/pax.rs`: unit tests (`mod tests`): the PR's cases, and LF/NUL/all
   byte values, lengths on the boundaries of their digits, bodies cut
   anywhere, wrong lengths, a path or a link smuggled inside a value,
   entries after binary records. On unpatched 0.4.46, 9 of the 10 that
   read records fail (logs/dev4/tar_tests_unpatched.txt in the project).
3. `Cargo.toml`: the crate's own, without its examples, its integration
   tests and the dev-dependencies only those use: the crate ships none of
   the test archives they read. `tempfile`, which the unit tests use,
   stays. Left out of this copy for the same reason: `examples/`,
   `tests/`, `.github/`, the crate's `Cargo.lock`, `.gitignore`.
4. `Cargo.lock` here is this copy's own, for running its tests offline
   (`cargo test --offline --lib` in this folder); the workspace's lock
   names this copy by path.

The whole difference from the crate, for `Cargo.toml` and `src/`, is
`analysis/pax/tar-0.4.46-skyward.diff` in the project.

## Dropping it

Once a release of `tar` reads records by their length, remove the
`[patch.crates-io]` entry and this folder, update the dependency, and run
`skyward-backup`'s tests, which hold the same cases from Skyward's side.
