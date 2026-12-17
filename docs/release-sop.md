# Iris release SOP

## 1. Confirm the repository and release channel

- Run `git remote get-url origin` and `git status --short --branch` in the release checkout. The production remote is `Nyapurasu/Iris`, as is the update repository in [`release.toml`](../release.toml). Review pending changes before preparing the release.
- Agree on the channel and version before pushing a tag. Stable releases use `vX.Y.Z`. Release candidates use `vX.Y.Z-rc.N`, where `X.Y.Z` is the next version computed from the changesets. Use the manual `nightly` workflow for nightly builds. Its dry run checks signing and builds both architectures without publishing.
- Use the repository's Actions workflows for official packages. The publish job reads `MINISIGN_SECRET_KEY` from GitHub Actions and signs the update files there.

## 2. Prepare the stable release commit

Record user-visible changes in `.changeset/` with English and Simplified Chinese text only. Link relevant issues directly after each entry. Keep historical Traditional Chinese notes unchanged. Run the repository tools and inspect the generated version, lockfile, licenses, and changelogs before committing.

```bash
cargo xtask status
cargo xtask version
cargo update --workspace
cargo xtask licenses
git add Cargo.toml Cargo.lock CHANGELOG*.md .changeset/ THIRD_PARTY_LICENSES.md
git diff --cached --check
git diff --cached --stat
```

Run `cargo fmt --all --check` and the applicable local checks before pushing. Commit the reviewed changes and land the release commit on `main`. For an RC, keep the changesets and use `cargo run --locked -q -p xtask -- release-version rc --number N` to determine the version. The tag workflow validates that value.

## Archive Tools before an Iris tag

Run the **Archive Tools** workflow on the verified `main` commit with `publish` enabled when the app needs a new component release. The workflow builds both Windows architectures and signs the manifests with the official update key, uploads all six assets to the versioned draft, then makes it public as a prerelease. The app's component URL and the workflow's tag must agree. Wait for the workflow to verify the public hashes and install the extension into an empty test store. The app release workflow also checks that the download succeeds before publishing Iris.

## 3. Wait for CI on the exact commit, then push the tag

After the release commit lands on `main`, fetch `origin` and identify its full commit SHA. Look up the `ci.yml` run for that SHA on `main` from a `push` event. Confirm its conclusion is `success`. The release checks include spelling, Rust formatting, unused dependencies, strict Clippy, dependency advisories, tests with and without optional plugins, and workflow lint. GitHub CLI users can list the matching run and wait for it as follows. The Actions page shows the same information.

```bash
# Set commit to the full SHA of the release commit on origin/main.
gh run list --repo Nyapurasu/Iris --workflow ci.yml --branch main \
  --event push --commit "$commit" --json databaseId,headSha,status,conclusion,url
# Set ci_run_id to the databaseId of the matching run.
gh run watch "$ci_run_id" --repo Nyapurasu/Iris --exit-status
```

Once the matching run passes, create an annotated tag on the **verified SHA**. Push only the intended tag. In this example, `$version` is the output of `cargo run --locked -q -p xtask -- release-version stable` from the release commit. For an RC, use the validated RC version in the same commands.

```bash
git tag -a "v$version" "$commit" -m "Iris $version"
git push origin "refs/tags/v$version"
gh run list --repo Nyapurasu/Iris --workflow release.yml --branch "v$version" \
  --event push --commit "$commit" --json databaseId,headSha,status,conclusion,url
# Set release_run_id to the databaseId of the matching run.
gh run watch "$release_run_id" --repo Nyapurasu/Iris --exit-status
```

The [`release` workflow](../.github/workflows/release.yml) validates the tag, reruns the main CI checks on the tagged commit, and builds the x64 and ARM64 packages. The publish job signs the update files, uploads and checks each asset on a draft, then makes the Release public.

## 4. Verify the public release

1. Verify that the GitHub Release is public with the intended tag and channel, and that the tag points to the verified commit. For stable, confirm that [GitHub latest](https://github.com/Nyapurasu/Iris/releases/latest) resolves to it.
2. Check the x64 and ARM64 portable EXEs and installers. Each of the four EXEs has a `.sha256` and `.minisig`. Compare the four SHA-256 files with GitHub's asset digests or hashes computed from the downloads.
3. Check the bilingual release body (Simplified Chinese and English), English notes, Simplified Chinese changelog, and their two `.minisig` files, plus `THIRD_PARTY_LICENSES.md`. Check `iris-video-conversion.json` and its `.minisig` against the runtime descriptor in the tagged source. Iris fetches and checks the pinned FFmpeg bundle from its provider when Video Conversion needs it. That makes 19 uploaded assets for a stable release. GitHub's source archives are separate.
4. For a stable release, open the rendered README and verify that the Shields.io download badge shows the public stable version and links to its Release. The text download link also points to `/releases/latest` and works independently of the badge. The CI badge is the official GitHub Actions badge for pushes to `main`.
5. Report the version, release link, successful Actions run, and completed checks.

## If a check or publish step fails

- Diagnose the exact failed job and step. A dependency advisory needs a patched dependency and a fresh audit. Keep the spelling, formatting, and Clippy checks active while correcting findings.
- For a failed publish, check the Release page and job log before rerunning. If that attempt left an incomplete draft for the same tag, verify it belongs to that attempt and clear the draft before retrying. Keep public tags and existing release assets intact. Ship changes to a published version as a new patch release.
- If the version badge fails to load, check the GitHub Release and the README text link first. Compare the SVG returned by Shields.io with the image actually loaded by GitHub's image proxy. A proxy error can temporarily hide an otherwise valid badge while the stable download remains available.

## What happened with v0.1.1

The v0.1.1 tag workflow built and published successfully. The `main` CI run for the same commit failed independently. The old tag workflow ran tests and packaging without waiting for the full CI workflow, which allowed both outcomes. [v0.1.1 CI](https://github.com/Nyapurasu/Iris/actions/runs/47862835024) · [v0.1.1 release workflow](https://github.com/Nyapurasu/Iris/actions/runs/47863139360)

| Check | Cause | Correction in v0.1.2 |
| --- | --- | --- |
| `typos` | EPUB's `OPF` term and `.opf` extension were flagged as misspellings. | Added the format term to the spelling allowlist. |
| `cargo fmt --all --check` | `crates/core/src/index_service/tests/journal.rs` had a formatting difference. | Formatted the file and passed the check. |
| `cargo deny` | The lockfile selected `serde_json 1.0.154`, affected by `RUSTSEC-2026-0649` and `RUSTSEC-2026-0650`. | Updated the lockfile to the patched `1.0.157` and regenerated the license bundle. |
| Optional plugin host | Strict Clippy turned plugin-enabled lint findings into errors, so the following plugin tests were skipped. | Corrected the findings, kept narrowly scoped exceptions for existing UI code where needed, and passed the plugin tests. |

v0.1.2 retained the v0.1.1 release and shipped the fixes under a new tag. It was the first stable release to pass full CI on both `main` and the tag, then publish from a fully uploaded draft. [v0.1.2 main CI](https://github.com/Nyapurasu/Iris/actions/runs/47961635601) · [v0.1.2 release workflow](https://github.com/Nyapurasu/Iris/actions/runs/47962877523)
