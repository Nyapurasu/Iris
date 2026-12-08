# Contributing

Bug reports, feature ideas, UI suggestions, and pull requests are welcome on
[Nyapurasu/Iris](https://github.com/Nyapurasu/Iris). The notes below cover our pull request
review policy, building Iris yourself, and the conventions enforced by CI.

## Pull Request Policy

Pull requests are accepted **after maintainer review and approval** (`@Nyapurasu`). Before opening
a pull request, please review the boundaries below so your effort is not wasted:

- **Maintainer review required:** Every PR is reviewed and tested manually before merging. Keep
  changes focused, small, and easy to audit, with a clear description of what changed and why.
- **No UI change PRs:** Pull requests that alter UI layout, visual styling, themes, spacing, or
  interface components are **not accepted**. If you have UI suggestions or visual feedback, please
  open an [Issue](https://github.com/Nyapurasu/Iris/issues) to discuss ideas instead.
- **No unsolicited administrator elevation:** Do **not** add code that proactively requests or
  triggers administrator privileges / UAC elevation (for example manifests, auto-relaunch as admin,
  or unprompted elevated COM/service actions). Existing opt-in system actions only elevate when
  explicitly triggered by the user.
- **No unsolicited network connections:** Do **not** add telemetry, analytics, crash reporting
  uploads, remote API calls, or background network requests. Network access in Iris is strictly
  limited to user-initiated remote locations (SMB / SFTP / WebDAV) and the existing
  Minisign-verified GitHub Releases update check.

If you are reporting a bug, opening an [Issue](https://github.com/Nyapurasu/Iris/issues) with
reproduction steps (note: **Settings → About → Report a problem** copies the version and recent log
for you) is always appreciated.

## Development

```bash
cargo iris                     # run
bash .github/run-iris-tests.sh # active Iris test suite (requires cargo-nextest)
cargo lint                     # clippy with -D warnings
cargo fmt --all
```

Tests run with [cargo-nextest](https://nexte.st) (`cargo install cargo-nextest --locked`).
CI runs on pushes to `main` and on pull requests: fmt, [typos](https://github.com/crate-ci/typos)
(spelling), [cargo-shear](https://github.com/Boshen/cargo-shear) (unused dependencies), clippy,
tests and `cargo deny`. Run the same checks locally with `typos` and `cargo shear`
(`cargo install typos-cli cargo-shear --locked`).

Lints are set once in the workspace `Cargo.toml` (`clippy::pedantic` on, with a short list of
documented exceptions) and the rest of clippy's configuration in `clippy.toml` (std's locks are
disallowed in favor of `parking_lot`). `todo!`, `dbg!`, `println!`, `mod.rs` files and unsafe
blocks without a `// SAFETY:` comment or with more than one unsafe operation fail the build. A lint
exception in code is `#[expect(..., reason = "...")]`, not `#[allow]`, so one the code no longer
needs is reported. Comments explain why, not what.

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org):
`feat(search): add size filter`, `fix(dnd): keep selection after drop`. Keep the subject under
72 characters; use the body, if needed, for why. To check them locally, run
`git config core.hooksPath .githooks` once.

Ground rules for the code:

- Nothing slow on the UI thread: file system, shell and network calls run on background
  threads and report back.
- The registry is only written by the opt-in "Open folders in Iris" setting, only under
  `HKEY_CURRENT_USER\Software\Classes`, through `iris_core::folder_handler` (previous values
  backed up and restored exactly when the setting is turned off). The one exception is Iris's
  COM class for programs running as administrator, under `HKEY_LOCAL_MACHINE\Software\Classes`
  (`iris_core::folder_handler::machine`), written and removed only by a short elevated run of the
  exe that the user explicitly approved (`--register-elevated`, `--unregister-elevated`). Tests use
  the in-memory registry, never the real one. The optional index service is installed only when the
  user asks, with administrator approval (the Service Control Manager then records it under
  `HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services`).
- Third-party shell extensions are never loaded into the Iris process; the Windows context
  menu is read in a separate `--shell-host` process.
- UI text lives in `crates/app/locales/app.yml` and `crates/core/locales/core.yml`
  (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).
- Anything Iris leaves on the system outside its own folders (a shortcut, a Credential Manager
  entry, the jump list, the search service) must also be undone by "Remove Iris from this PC"
  (`crates/app/src/uninstall.rs`). Try `iris --uninstall` only on a copy of the exe with
  `APPDATA` and `LOCALAPPDATA` pointing into `%TEMP%` and `IRIS_UNINSTALL_SANDBOX=1`, which leaves
  out the service, saved passwords and the jump list; `--dry-run` only lists the steps.
- "Report a problem" passes the log through `iris_core::scrub`, which hides the profile folder,
  account, computer and server names. Still never log passwords or file contents.
- Tests must not touch real user files; use `FakeFs` or a temp directory made with the `tempfile`
  crate (`tempfile::tempdir()`, deleted on drop, also when a test panics), not a name of your own
  under `%TEMP%`.
- Files under `%APPDATA%\Iris` and `%LOCALAPPDATA%\Iris` are located only through
  `crates/platform/src/paths.rs`.
- Calls into the operating system go in `crates/platform` (`iris-platform`), one module per system
  (`windows` so far). It never depends on `iris-app` or GPUI: what it needs of the app (settings,
  translated words, the version) is passed in, and the text users see for its errors is the app's
  (`crates/app/src/shell.rs`). Only the glue that needs the app stays in
  `crates/app/src/platform/`.
- `render` only draws: no system calls, no file writes, and no copy of the state built only to
  compare it with the last frame's (compare a revision or the fields in place).
- UI layout, component styling, and design rules live in `iris_ui::components` and
  [docs/design.md](docs/design.md); see also [docs/architecture.md](docs/architecture.md) for crate
  dependencies and source checks.
- GPUI's code in `third_party/` changes only with a patch in `third_party/patches/`
  (`cargo xtask gpui-patches export`, then `check`; see
  [third_party/README.md](third_party/README.md)).
- Code, comments, log messages and tests are in English.

## Releases

Iris ships as a single executable (and installer). There are three channels:

| Channel | Version | When |
| --- | --- | --- |
| Nightly | `0.2.0-nightly.20261110` | by hand (Actions › nightly › Run workflow) |
| RC | `0.2.0-rc.1` | before a stable release |
| Stable | `0.2.0` | after the RC |

The nightly workflow's daily schedule is off for now, so the releases page isn't flooded with
prereleases; it still has a dry-run option that builds both exes without publishing.

Record user-visible changes as changesets:

```bash
cargo xtask change minor "Tabs can be reordered by dragging" --zh-TW "分頁可以拖曳排序" --zh-CN "标签页可以拖动排序"
cargo xtask status
```

`patch` is a fix, `minor` a feature, `major` a breaking change. The files in `.changeset/` use
the same format as changesets and knope, with the two translations added (see
`.changeset/README.md`): Iris shows each version's notes in the user's language, from the
changelogs built into the exe.

Prepare the stable release commit and push it to `main`:

```bash
cargo xtask version
cargo update --workspace
cargo xtask licenses
git add Cargo.toml Cargo.lock CHANGELOG*.md .changeset/ THIRD_PARTY_LICENSES.md
git commit -m "chore(release): 0.2.0"
git push origin main
```

Wait for `ci` on that exact commit to pass, then push an annotated tag for it:

```bash
git tag -a v0.2.0 <verified-commit> -m "Iris 0.2.0"
git push origin refs/tags/v0.2.0
```

The `release` workflow checks the tag against the version xtask would publish, runs `ci` again on
the tagged commit, and builds both architectures. Only the publish job can write to the repository.
It verifies each draft upload before making the Release public. After it finishes, check the public
Release for the x64 and ARM64 portable builds and installers, signatures, and checksums.

If publishing fails, check the workflow and the Release page. If it left a draft for the tag, delete
that draft before rerunning the failed job. Keep published tags and assets intact. Ship fixes to an
already published version in a new patch release.

`cargo xtask build <nightly|rc|stable>` packages locally into `dist/` (`iris-<version>.exe` for
x64 and `iris-<version>-arm64.exe`, each with a `.sha256` used by the updater, release notes and
`THIRD_PARTY_LICENSES.md`). It first regenerates `THIRD_PARTY_LICENSES.md`, the full license texts
of everything in the exe, with [cargo-about](https://github.com/EmbarkStudios/cargo-about)
(`cargo install cargo-about --locked --features cli`; `about.toml` mirrors the `deny.toml`
allowlist); the exe embeds it for Settings › About › Licenses. `cargo xtask licenses` does only
that step; commit the file when dependencies change.
ARM64 needs the MSVC ARM64 build tools; `--arch x64` builds only x64. `cargo xtask publish <channel>` uploads to the repo in
`release.toml` and needs `GITHUB_TOKEN`; with `--prebuilt` it uploads what is already in `dist/`
instead of building.
