# Contributing to Anthem Mod Manager

Thanks for helping improve Anthem Mod Manager. Keep changes focused and preserve the safety of users' game installations.

## Branches

- `main` is the stable branch. Changes reach it through pull requests and validation, not direct feature commits.
- Start a new branch from up-to-date `main` for each independent change.
- Use a lowercase prefix and a short kebab-case description:
  - `feature/system-language` for a new capability.
  - `fix/ini-preservation` for a bug fix.
  - `docs/installation-guide` for documentation.
  - `chore/dependency-update` for maintenance or build changes.
- Do not mix unrelated changes in one branch or reuse another contributor's branch.
- `release_v1-dev` is the existing maintainer integration branch. It keeps its legacy name; use it only when the maintainer explicitly requests it. New contributors should follow the naming convention above.
- `0.4x-dev` is the maintainer integration branch for 0.4.x releases. Maintainer release branches may follow `<major>.<minor>x-dev`; external contributors should use the task-specific prefixes above.
- `0.5.0-dev` is the maintainer integration branch for the Rust 0.5.0 rewrite.

## Development

Use Windows, stable Rust for `x86_64-pc-windows-msvc`, Visual Studio Build Tools with the C++ x64 workload, and the Windows SDK. From the repository root:

```powershell
cargo run
```

Use your own test installation. Do not commit game data, mod binaries, credentials, downloaded packages, build output, or machine-specific paths.

## Pull requests

1. Use your own GitHub identity for commits and the pull request.
2. Keep commit subjects short and descriptive, using an imperative description such as `Fix INI preservation during updates`.
3. Open a PR targeting `main`, unless the maintainer has designated an integration branch.
4. Explain what changed, why it was needed, how it was tested, and any compatibility or migration concerns.
5. Include screenshots for visible UI changes and focused regression tests for changed behavior.
6. Update the README and directly related technical documentation.
7. Run tests and, for runtime/build changes, verify a portable build:

```powershell
cargo test --target x86_64-pc-windows-msvc
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
```

Do not commit the generated `target`, `build`, or `dist` folders. Test the native EXE by itself in a fresh folder. Verify the version and author properties and that the release ZIP contains only the EXE, README, and LICENSE.

## Required review before merging

**Every external contributor's PR must receive at least one approving review from a different person before it is merged.** The reviewer cannot be the PR author; the maintainer may provide this review.

The sole maintainer (`suderek22`) is exempt from the separate-reviewer requirement for their own PRs. Maintainer PRs still need a description, relevant tests/build validation, and passing applicable GitHub checks before merging. This is a standing maintainer policy, not a one-time exception.

For external PRs, an automated check or AI review does not replace the independent human review. Address requested changes and unresolved review discussions, and obtain a new approval after substantive changes invalidate an earlier review. The maintainer checks applicable approval requirements, test results, and merge readiness before merging.

This is the contribution policy. Any GitHub branch protection or rulesets should preserve the maintainer exemption while requiring external PR approval and dismissing stale approvals where supported; documentation alone does not configure those controls.

## Code and safety expectations

- Follow the existing Rust patterns and shared helpers.
- Keep network work off the GUI thread and report errors rather than silently treating failed checks as success.
- Validate download hosts and archive paths. Preserve existing INIs during updates.
- Manage only the installation selected by the user. Do not alter saves or unrelated game files.
- Use translatable interface strings with English fallback and preserve saved preferences.
- Add tests for the behavior introduced or fixed, without unrelated refactoring.

## Releases

The maintainer publishes releases after validated changes are merged into `main` and external-review requirements, when applicable, are met. The tag must match `APP_VERSION`, for example `v0.4.0`. Build from the release source, verify it matches the merged tree, and attach the portable Windows ZIP containing only the EXE, README, and LICENSE. Include its SHA-256 in the release notes, together with changes and limitations.
