# Runestone source snapshot

This snapshot contains the Runestone and Adwaita library sources and the
theme's `tokens.json`. Its source is the Runestone repository, kept at
`~/Dev/ui/runestone` in the local development workspace. The initial import
used commit `a03bb7af02d8e6b082749f57d861a8bd175c6d10`, when the source
repository had no remote URL or license file. Later updates are recorded in
Rustoco's Git history.

## Refresh the snapshot

Bring over the relevant library changes from a Runestone commit, including
new modules and changes to the theme's `tokens.json` that those changes need.
Review the diff for Rustoco-specific adjustments before replacing files, and
record the Runestone commit in the snapshot update.

Carry over any dependency changes while keeping Rune on the same Git revision
in both vendored manifests and Rustoco's root `Cargo.toml`. The root manifest
also applies Rune's crate patches. Update `Cargo.lock` if dependency resolution
changes.

From the Rustoco root, run both test suites:

```sh
cargo test --locked
cargo test --locked --features simulation
```
