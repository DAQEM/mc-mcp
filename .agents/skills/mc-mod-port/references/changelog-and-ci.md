# Changelog (Keep a Changelog) & GitHub Actions Conventions

Every DAQEM mod port must keep CI/publishing workflows, version metadata, and `CHANGELOG.md` up to date alongside code changes.

---

## 1. GitHub Actions Workflows (`.github/workflows/`)

Check every workflow file under `.github/workflows/` during Phase 2:

- **Release / publish workflow** (e.g., `.github/workflows/publish.yml`):
  - Update `on.push.branches` to `[ "<to_mc>" ]` (e.g., `[ "26.3" ]`).
  - Verify `java-version` matches the target JDK (`'25'` for MC 26.x).
  - Remember `publish.yml` reads the version from `./gradlew -q :common:printVersionName` and **fails if a git tag with that version already exists**—always bump `version` in `gradle.properties` to an unused tag.
- **CI / test workflow** (e.g., `.github/workflows/test.yml`):
  - Update `on.push.branches` to `[ "<to_mc>-dev" ]` (e.g., `[ "26.3-dev" ]`).
  - Verify `java-version` matches the target JDK.
- **Other workflows** (e.g., snapshot/PR workflows): update any hardcoded `<from_mc>` branch names, Minecraft versions, or JDK versions.

## 2. `gradle.properties` Publishing Metadata

Verify these fields in `<repo>/gradle.properties`:
- `version`: bumped to a new, untagged release version (for a new major MC version port, typically bump the major version number, e.g., `21.2.7` → `22.2.0` or `21.2.10` → `22.2.10`, matching the repo's tag history).
- `supported_minecraft_versions`: updated to `<to_mc>` (e.g., `26.3`).
- `release_type`: verify (`release` / `beta` / `alpha`) as appropriate.
- `curse_forge_dependencies` / `modrinth_dependencies`: update if upstream dependencies were added or renamed.

## 3. `CHANGELOG.md` Format (Keep a Changelog 1.1.0)

> **Important:** Do **not** overwrite a lowercase `changelog.md` file if the repository has one! Many repos use lowercase `changelog.md` as the Modrinth/CurseForge release banner read by `gradle/scripts/publishing.gradle`. The Keep a Changelog history always lives in uppercase **`CHANGELOG.md`**.

### Mandatory Header (Use Verbatim, Substituting `<ModName>`)

```markdown
# Changelog

All notable changes to <ModName> are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
```

### Section Structure

- Order versions newest-first using `## [<version>] - YYYY-MM-DD`.
- Group bullets under standard Keep a Changelog headings (omit empty sections):
  - `### Added`
  - `### Changed`
  - `### Deprecated`
  - `### Removed`
  - `### Fixed`
  - `### Security`
- Write concrete, technically accurate entries (not raw commit messages). For a Minecraft version port, include:
  - Target MC version and updated toolchain/dependency versions (Fabric API, Fabric Loader, NeoForge, NeoForm, ModDevGradle/Loom, Gradle, upstream DAQEM libs).
  - Migrated Minecraft/loader APIs and class/method replacements.
  - Mixin, Access Widener, and Access Transformer target/signature updates.
  - Datagen, resource, and testmod updates, plus any bug fixes discovered during the port.

### Reference Example

```markdown
# Changelog

All notable changes to Knot are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [22.2.10] - 2026-12-10

### Changed
- Ported Knot and `testmod` from Minecraft 26.2 to Minecraft 26.3 (Fabric API `0.169.0+26.3`, Fabric Loader `0.20.1`, NeoForge `26.3.0.119`, NeoForm `26.3-1`, ModDevGradle `2.0.150`, Gradle `9.9.4`).
- Migrated `ToolHooks` (`addStrippable`, `addFlattenable`, ...) from removed `AxeItem`, `ShovelItem`, and `HoeItem` classes to Minecraft 26.3's `BlockTransformer` component.
- Updated Mixin targets and signatures for Minecraft 26.3:
  - `KeyboardHandlerMixin` updated from `KeyEvent#scancode()` to `KeyEvent#keycode()`.
  - `FarmBlockMixin` updated from static `FarmlandBlock.turnToDirt` to instance `FarmlandBlock#turnToBaseBlock`.

### Fixed
- Replaced fragile `LocalCapture` in Fabric `LivingEntityFabricMixin#knot$onBlock` with `@ModifyExpressionValue` on `LivingEntity#applyItemBlocking`.
```

## 4. Backfilling `CHANGELOG.md` When Missing

If `<repo>/CHANGELOG.md` does **not** exist yet, create it and reconstruct the complete release history from the repository's beginning up to the new port:

1. **Inspect tags and version history:**
   ```bash
   git -C <repo> tag --sort=-creatordate --format='%(refname:short) %(creatordate:short) %(objectname:short)'
   git -C <repo> log --reverse --date=short --format='%h %ad %d %s'
   ```
   - If version bumps aren't all tagged, inspect `gradle.properties` changes over time:
     ```bash
     git -C <repo> log -p -S "version=" --date=short -- gradle.properties
     ```
2. **Group commits by released version** (newest at top, down to the initial release).
   - Use each tag's date (or the commit date where that `version=` was finalized) as `YYYY-MM-DD`.
   - Inspect commit diffs (`git show --stat <sha>`) where commit messages are vague so each bullet accurately describes the real feature, port, or bug fix.
   - Collapse trivial CI/formatting/version-bump-only noise unless meaningful, and group multi-commit features cleanly under `### Added`, `### Changed`, `### Removed`, or `### Fixed`.
3. **Add the new `<to_mc>` port section at the very top** with today's date (`YYYY-MM-DD`) and the bumped `version` from `gradle.properties`.
