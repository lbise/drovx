# Operator setup for signed releases

Do this **before** enabling release tag pushes. No signing material belongs in
the checkout or in repository-wide secrets. No manual dispatch or second
approval is part of the [release contract](signed-releases.md).

1. Protect `main`, require CI and review workflow changes. Add active tag
   rulesets covering `v*` (all stable tags). Restrict **creation** to release
   operators, and separately forbid updates and deletion, including force pushes
   and creator bypass. Only tag reviewed main history: the workflow definition
   itself comes from the tagged commit. GitHub's protected-ref flag alone does
   not establish who can create a tag.
2. Create the `release-signing` GitHub Actions environment with selected **tag**
   deployments matching `v*` only, no branches or PR refs and no required
   reviewers. Do not enable publication if the repository plan cannot enforce
   these restrictions. Keep default workflow token permissions read-only. Only
   `publish` needs `contents: write`; do not supply a PAT. Restrict changes to
   Actions workflows and these rules to trusted maintainers.
3. Provision a dedicated Ed25519 key using OpenSSL 3 on a trusted machine.
   Keep the private key and recovery copy secure. In **that environment only**,
   set secret `RELEASE_PRIVATE_KEY` to the multiline unencrypted PKCS#8 PEM and
   variable `RELEASE_PUBLIC_KEY` to its SPKI public PEM. For example, generate
   outside the repository with `umask 077`, `openssl genpkey -algorithm Ed25519
   -out signing.pem` and `openssl pkey -in signing.pem -pubout -out verify.pem`.
   Authenticate `verify.pem` independently and distribute it to client builders
   for pinning. Rotation requires clients to trust the new key before changing
   the signer. Never use fixture keys.

## Releasing with protected main

1. Start on an up-to-date `main`. Run `scripts/release.sh` and answer **no**
   to the combined push. It isn't atomic: required CI can reject the new main
   commit while accepting its immutable tag. Only use the combined push if
   main can already accept the exact commit and both refs can land together.
2. Replace `vX.Y.Z` below with the local tag. Push the release commit to a
   branch **without** the annotated tag, even if `push.followTags` is enabled:

   ```sh
   tag=vX.Y.Z
   git push --no-follow-tags origin "HEAD:refs/heads/release/$tag"
   ```

   Open a PR to `main`, pass CI and merge with **Create a merge commit**.
   Preserve the tagged SHA: squash and rebase rewrite it. If the exact commit
   can't land, stop before pushing the tag.
3. Fetch main and verify that it contains the tag's commit. Only then push
   **just** that tag (the release approval):

   ```sh
   git fetch --no-tags origin refs/heads/main:refs/remotes/origin/main &&
     git merge-base --is-ancestor "refs/tags/$tag^{commit}" refs/remotes/origin/main &&
     git push --no-follow-tags origin "refs/tags/$tag:refs/tags/$tag"
   ```

The build runs without the environment or a write token. Signing uses a fresh
runner without repository permissions, checks its signature with the public
pin, and never executes the artifacts. Publication uses another fresh runner,
no signing environment and `--verify-tag`. Only after all five assets upload
to a draft does it make the release public. If an upload fails, inspect and
remove the incomplete draft before retrying. Re-run **all jobs** at the same
immutable tag so the attempt-scoped artifacts match; never move the tag.

## Smoke record

- **Linux x86-64:** headless fixture checks cover both `--version` outputs and
  static host linkage. The tag job repeats these checks on the real pair.
  Graphical smoke pending: verify all assets, launch in a disposable Linux
  profile, check the window and open a test agent pane.
- **WSLg:** not run. Repeat with the same verified pair on the distro's own
  filesystem (not `/mnt/c`); check Wayland display, window and test agent pane.
  See [ADR 0002](adr/0002-on-windows-the-app-runs-in-wsl.md) for GPU fallback.

Neither smoke checklist is an extra approval gate. No live release was used
for workflow testing.
