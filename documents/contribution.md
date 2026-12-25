# Contributing to Anthem Mod Loader

Thanks for helping improve Anthem Mod Loader. Keep changes focused and preserve the safety of users' game installations.

## Branches

- `main` is the stable branch. Changes reach it through reviewed pull requests, not direct feature commits.
- Start a new branch from up-to-date `main` for each independent change.
- Use a lowercase prefix and a short kebab-case description:
  - `feature/system-language` for a new capability.
  - `fix/ini-preservation` for a bug fix.
  - `docs/installation-guide` for documentation.
  - `chore/dependency-update` for maintenance or build changes.
- Do not mix unrelated changes in one branch or reuse another contributor's branch.
- `release_v1-dev` is the existing maintainer integration branch. It keeps its legacy name; use it only when the maintainer explicitly requests it. New contributors should follow the naming convention above.

## Development

Use Windows and Python 3.12 or later. From the repository root:

```powershell
python -m venv .venv
.\.venv\Scripts\Activate.ps1
python -m pip install -r documents\requirements.txt
python run.py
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
python -m unittest discover -s tests -v
python build.py
```

Do not commit the generated `build` or `dist` folders. Keep the complete portable folder when testing; moving only the EXE is not sufficient.

## Required review before merging

**Every PR must receive at least one approving review from a different person before it is merged.** The reviewer cannot be the PR author. This applies to maintainer-authored PRs too.

An automated check or AI review does not replace the independent human review. Address requested changes and unresolved review discussions, and obtain a new approval after substantive changes invalidate an earlier review. The maintainer checks approval, test results, and merge readiness before merging.

This is the contribution policy. GitHub branch protection or rulesets should also enforce one approving review and dismiss stale approvals when available; documentation alone does not configure those controls.

## Code and safety expectations

- Follow the existing Python/PySide6 patterns and shared helpers.
- Keep network work off the GUI thread and report errors rather than silently treating failed checks as success.
- Validate download hosts and archive paths. Preserve existing INIs during updates.
- Manage only the installation selected by the user. Do not alter saves or unrelated game files.
- Use translatable interface strings with English fallback and preserve saved preferences.
- Add tests for the behavior introduced or fixed, without unrelated refactoring.

## Releases

The maintainer publishes releases after the reviewed changes are merged into `main`. The tag must match `APP_VERSION`, for example `v0.3.6`. Build from the merged source and attach the portable Windows ZIP and its SHA-256 checksum, with release notes describing changes and limitations.
