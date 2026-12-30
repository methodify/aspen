# Release Aspen

A release has two parts: GitHub builds the programs and the hosted console from a tag, and the
workspace image is built and published from a maintainer's machine.

## Before you tag

1. Run the checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, `npx tsc --noEmit -p .` and `npx vitest run` in `ui`,
   `scripts/check-style`, and `scripts/check-spawns`.
   If Claude Code was updated since the last release, also run
   `cargo test -p aspen-node --lib shown_only -- --ignored`: it checks which tools a side copy is
   shown, and needs no sign-in.
2. In `BACKLOG.md`, turn the **Queued** headings into **Shipped** ones with the date and the version.
3. Set the version in `Cargo.toml`, and commit it with `Cargo.lock`.

## Release

1. Push `main`, then an annotated tag `v<version>`.
2. Wait for the release workflow. Until its console job ends, don't push to `main`: that job
   publishes the hosted console from there.
3. Check that the release has its 10 files, and that each matches `SHA256SUMS`.

## Publish the workspace image

Do this after the release has its files. The image holds the release's own Linux program, not a new
build of it.

```
scripts/workspace-image build <version>
scripts/workspace-image push <version>
```

`build` stops if the program doesn't match the release's `SHA256SUMS`, or doesn't name the tag's
commit. `push` prints the digest and what's inside: Aspen, Claude Code, and Litestream. Send those
lines to whoever maintains the controller's release page.

The first time on a machine:

1. Tell the clone where the image goes, and which repo it takes its access from:
   `git config aspen.workspaceImage <registry>/<owner>/<name>` and
   `git config aspen.workspaceSource <the repo's URL>`.
2. Sign Docker in to the registry with a token that can write packages.

The first push under a new name can end with `denied` after the layers are up. Run `push` again.

The first time under a new name, an owner of the package opens its page after the push, connects it
to the repo whose readers may pull it, and lets it inherit that repo's access. Check that it's private.

To make an image again without a new release, for example for a newer Claude Code, give it a tag of
its own: `scripts/workspace-image build 0.87.3-2`. A published tag never changes.
