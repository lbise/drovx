# Signed Linux releases

Pushing a **new protected** `vX.Y.Z` tag is the approval. With required CI on
main, decline the push in `scripts/release.sh`, land the exact release commit
and verify main contains it before pushing only the tag. Follow the
[operator setup and push sequence](release-operator.md). A local tag, a branch
push or a manual build cannot publish.

[Release](../.github/workflows/release.yml) requires the tagged commit to be
reachable from main, `X.Y.Z` to equal `[workspace.package].version` and the
first git-cliff heading to be for that version. It runs the same locked checks
as PRs, without restoring build caches. On success it signs and publishes a
single GitHub Release. Linux x86-64 and WSLg use the same files (inside Linux,
not a Windows executable; see [ADR 0002](adr/0002-on-windows-the-app-runs-in-wsl.md)).

## Client contract

One stable tag, five assets with fixed, case-sensitive names:

* `release.json`: UTF-8 JSON. `version` is the stable version without `v`,
  `target` is `x86_64-unknown-linux-gnu`, `host_target` is
  `x86_64-unknown-linux-musl`. `sha256` maps each of the following three
  filenames to its lowercase hex SHA-256 digest over the exact file bytes.
* `drovx` and `drovx-agent-host`: uncompressed executables. Both report
  `NAME X.Y.Z (vX.Y.Z)` with `--version`. The host is static.
* `CHANGELOG.md`: the **entire** git-cliff file from the tagged commit. Use
  the `## X.Y.Z (YYYY-MM-DD)` sections newer than the installed version through
  the offered version, including skipped releases. The GitHub body isn't trusted.
* `release.sig`: raw 64-byte Ed25519 signature of **all** `release.json` bytes,
  including its final LF. Do not parse and reserialize before verifying.

Pin the operator-authenticated Ed25519 public key in the client at build time
(SPKI PEM, or its decoded 32-byte Ed25519 public key). Never fetch a pin from
the offer. Reject a failed signature, wrong target or tag, missing/duplicate
fields, non-stable or non-newer version. Hash the notes before displaying them
and both binaries before making either executable. Use only the fixed filenames,
not arbitrary paths from downloaded data. A signature alone does not prevent
rollback. Installation, approval and the update UI are separate client work.

## Disposable verification

[`scripts/fixtures/release/`](../scripts/fixtures/release/) contains the five
assets for `v1.2.3` and a **test-only** `test-public.pem`. The private key was
discarded. The two shell stand-ins only report versions, not real ELF programs.
Use them for updater tests in a temporary directory. Never ship this pin.

```sh
(cd scripts/fixtures/release && openssl pkeyutl -verify -rawin -pubin \
  -inkey test-public.pem -in release.json -sigfile release.sig)
python3 scripts/test-release.py
```

The harness uses Python 3.11+ with PyYAML, Git, jq, OpenSSL 3, binutils and a C
compiler with static libc. It runs the workflow steps with local commits (no
real tags), disposable keys, static/dynamic host samples and a shell stub in
place of `gh`. It cannot test GitHub's rulesets or a live upload.
