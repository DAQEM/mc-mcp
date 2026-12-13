---
name: mc-mod-port
description: >-
  Port a dual-loader Minecraft 26.x mod (Common + Fabric + NeoForge + Knot)
  from one major Minecraft version to another (e.g. 26.2 to 26.3) end-to-end
  using `mc-mcp` for API/bytecode/Mixin resolution and `mc-test` for real
  in-game server/client verification. Use this skill whenever the user asks to
  port, upgrade, or migrate a Minecraft mod to a new version.
---

# Porting a Minecraft 26.x Mod (`mc-mcp` + `mc-test`)

Follow this deterministic 6-phase workflow. **Never guess Minecraft, Fabric, NeoForge, or library signatures**—always verify against `mc-mcp` before editing code, and always validate in real JVMs with `mc-test` before declaring the port complete.

## Non-Negotiable Porting Rules

1. **Source of Truth = `mc-mcp`:** Before replacing any changed MC/loader API, query `search_symbols`, `get_source`, or `inspect_bytecode` on the target `<to_mc>` profile.
2. **Keep Workspace Synced:** Keep `mc-mcp watch` running (or re-run `mc-mcp watch --once` after edit batches) so `validate_hooks` and `resolve_knot_modules` evaluate your live uncommitted edits (workspace priority `100` > Maven `50` > vanilla `10`).
3. **Maintain Dual-Loader Parity:** Update `common`, `fabric`, `neoforge`, and any `testmod-*` subprojects together. Never leave one loader broken or out of parity.
4. **Static + Runtime Verification:** `mc-mcp`'s `validate_hooks` catches broken `@Mixin`/`@Shadow`/`@Accessor`/`@Invoker`/method selectors, `.accesswidener`, and `accesstransformer.cfg` statically, while `mc-test audit` executes `MixinEnvironment.audit()` to catch broken `@At(target = ...)` bytecode injection targets and classloading issues at runtime. Both must pass.
5. **Never Pollute Target Repo:** Let `mc-test` inject its agent via ephemeral sandboxes; never add `mc-test-agent` to the mod's committed Gradle files.

---

## Phase 1: Preflight & Impact Discovery

1. Inspect `<repo>/gradle.properties`, `settings.gradle(.kts)`, `build.gradle(.kts)`, and subproject build files to determine `<from_mc>`, `<to_mc>`, Java version, Gradle/Loom/ModDevGradle plugin versions, and upstream mod dependencies.
2. Confirm `mc-mcp` readiness:
   - Ensure `<to_mc>` (and `<from_mc>` for diffing) are indexed in `mc-mcp` and the active `mc-mcp` profile targets `<to_mc>`.
   - Sync updated Maven dependencies into `mc-mcp` using `sync_maven_artifact` (repositories: `daqem-releases`, `daqem-snapshots`, `fabric`, `neoforge`) with `attach_to_profile: true`.
   - Sync the current workspace into the profile:
     ```bash
     mc-mcp watch --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --profile <target-profile> --dir <repo> --once
     ```
3. Confirm `mc-test` readiness for `<to_mc>`:
   - Call `mc_test_doctor` (or `mc-test doctor --mc <to_mc>`).
   - If cached agent jars for `<to_mc>` are missing, run `mc-test build-agent --mc <to_mc>`.
   - **Stop and port `mc-test-agent` first** (using the `mc-test-dev` skill) if `mc-test`'s own agent does not yet target `<to_mc>`.
4. Run impact discovery via `mc-mcp`:
   - `diff_versions(origin: "minecraft", from_version: "<from_mc>", to_version: "<to_mc>", check_profile_impact: true)`
   - `diff_versions` for each upgraded Maven dependency (`group:artifact`)
   - `validate_hooks()`
   - `resolve_knot_modules()`
   - Read [references/mc-mcp-porting-playbook.md](./references/mc-mcp-porting-playbook.md) for exact query patterns.

---

## Phase 2: Bump Build System, Dependencies, CI & Loader Metadata

Follow [references/gradle-and-loader-checklist.md](./references/gradle-and-loader-checklist.md) and [references/changelog-and-ci.md](./references/changelog-and-ci.md):

1. Update `gradle.properties` (and `gradle/libs.versions.toml` if used):
   - `minecraft_version`, `neo_form_version`, `fabric_loader_version`, `fabric_version`, `neoforge_version`
   - Upstream ecosystem versions (`knot`, `uilib`, `yamlconfig`, `arc`, etc.)
   - Publishing properties: bump `version` to an untagged release version (matching the repo's versioning scheme—never reuse an existing git tag), and update `supported_minecraft_versions` to `<to_mc>`.
2. Update Gradle wrapper and plugin versions (`fabric-loom`, `net.neoforged.moddev`, `mod-publish-plugin`, `architectury` if used) if `<to_mc>` requires newer plugins.
3. Update GitHub Actions workflows (`.github/workflows/`):
   - Release/publish workflow (`publish.yml`): update `on.push.branches` to `[ "<to_mc>" ]` and verify `java-version`.
   - Test/CI workflow (`test.yml`): update `on.push.branches` to `[ "<to_mc>-dev" ]` and verify `java-version`.
   - Update any other workflows containing hardcoded `<from_mc>` branch names or MC/Java versions.
4. Update loader metadata & mixin configs:
   - `fabric/src/main/resources/fabric.mod.json` (and `testmod-fabric` if present): `"minecraft"`, `"fabricloader"`, dependency bounds.
   - `neoforge/src/main/resources/META-INF/neoforge.mods.toml` (and `testmod-neoforge`): `minecraft` and `neoforge` version ranges.
   - `*.mixins.json`: verify `"compatibilityLevel": "JAVA_25"` (or target JDK).
5. If `<repo>/mc-test/config.yaml` exists, update `mc_version` and `launcher.loader_extra_mods` / `fabric_loader_version` / `neoforge_version` to `<to_mc>`.

---

## Phase 3: Migrate Hooks (Mixins, Access Wideners, Access Transformers) & Code

Work from lowest-level breakage upward: **Hooks → Common → Fabric → NeoForge → Testmods → Resources**.

1. **Repair all Mixins, `.accesswidener`, and `accesstransformer.cfg` first** using [references/mixin-and-hook-repair.md](./references/mixin-and-hook-repair.md):
   - Use `inspect_bytecode(fqcn, include_inherited: true)` to get exact `<to_mc>` JVM descriptors and access flags.
   - Use `get_source(fqcn, member: "...")` to verify method body call sites for `@Inject` / `@Redirect` / `@ModifyExpressionValue` / `@WrapOperation` `@At(target = ...)` selectors and LVT indices (`@ModifyVariable`).
   - Keep Fabric `.accesswidener` and NeoForge `META-INF/accesstransformer.cfg` semantically equivalent!
2. **Migrate Java sources (`common/`, `fabric/`, `neoforge/`, `testmod-*`):**
   - For each impacted file from `diff_versions`, inspect `<to_mc>` replacements with `search_symbols` + `get_source`.
   - Preserve server/client classloading isolation (never reference `net.minecraft.client.*` from common/server paths).
3. **Migrate resources (`assets/` & `data/`):**
   - Verify changed vanilla tags, recipes, loot tables, models, or blockstates via `search_resources(namespace: "minecraft", ...)`.
4. **Re-sync and statically verify hooks & Knot parity:**
   ```bash
   mc-mcp watch --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --profile <target-profile> --dir <repo> --once
   ```
   - Call `validate_hooks()` → must report **`errors: 0`**.
   - Call `resolve_knot_modules()` → verify `parity_ok: true` for all services and zero missing config references.

---

## Phase 4: Compile & Build Verification

Run a full clean build across all subprojects (including testmods and jar packaging):

```bash
cd <repo> && ./gradlew build --no-daemon
```

- For any remaining compiler error, query `mc-mcp` (`get_source` / `inspect_bytecode`) instead of guessing parameter order or return types.
- Repeat `mc-mcp watch --once` + `validate_hooks()` after code fixes so hook diagnostics stay at `0` errors.

---

## Phase 5: Real In-Game Verification (`mc-test`)

Run all three verification tiers across **both Fabric and NeoForge**. Prefer `mc-test-mcp` tools (`mc_test_audit`, `mc_test_run`, `mc_test_read_artifacts`) when connected; otherwise run the CLI.

### Tier 1 — Boot + `MixinEnvironment.audit()` (Server & Client)
```bash
mc-test audit <repo> --mc <to_mc> --loaders fabric,neoforge --sides server,client
```
*(Pass `--headed` on a local desktop if `Xvfb` is not installed.)*
- Catches broken `@At(target = ...)` bytecode injection targets, missing Access Widener/AT entries, `ModLoadingException`, client-only class leaks on dedicated servers, and startup `ERROR`/`FATAL` logs.

### Tier 2 — Declarative YAML E2E Suite (`gradle_dev`)
If `<repo>/mc-test/` exists (or an external suite is provided via `--suite`):
```bash
mc-test run <repo> \
  --loaders fabric,neoforge \
  --junit mc-test-results/junit.xml \
  --output-dir mc-test-results
```
- If no suite exists yet and the user wants basic runtime coverage, scaffold one with `mc-test init <repo>` (see `mc-test-author` skill).

### Tier 3 — Production Release Jars & Multi-Mod Stack
Verify built release jars (`<loader>/build/libs/*.jar`) without Gradle to catch jar-in-jar, metadata, Mixin refmap/packaging, or dependency range bugs:
```bash
mc-test run <repo> --mode production --loaders fabric,neoforge --output-dir mc-test-results-prod
```

### Triaging Runtime Failures
When any tier fails:
1. Call `mc_test_read_artifacts(output_dir: "...")` (or inspect `report.json`, `captured_errors.json`, `logs/server.log`, `logs/client-*.log`, `last_screen.json`, and `diffs/**/*.diff.png`).
2. Look up the crashing vanilla/loader class and method in `mc-mcp` (`get_source` + `inspect_bytecode`) to diagnose the exact `<to_mc>` behavioral change.
3. For visual snapshot diffs (`dssim > max_dssim`): inspect `*.diff.png` + `failure-*.png`. Only run `mc-test update-snapshots <repo> --loaders fabric,neoforge` if the visual change is an intentional `<to_mc>` rendering/vanilla change—never to hide a broken UI port.
4. Re-run the failing case quickly with `--filter "*<case_name>*"`, then re-run the full dual-loader suite.

---

## Phase 6: Changelog, Final Parity & Cleanliness Gate

Before concluding:
1. **Create or update `CHANGELOG.md`** following [references/changelog-and-ci.md](./references/changelog-and-ci.md):
   - Always use the standard Keep a Changelog 1.1.0 header (`All notable changes to <ModName> are documented in this file.`).
   - **If `CHANGELOG.md` does not exist yet**, create it and walk back through `git` tags and commit history from the initial commit to now to generate complete versioned entries, then add the new `<to_mc>` port entry at the top.
   - **If `CHANGELOG.md` already exists**, prepend a `## [<version>] - YYYY-MM-DD` section at the top documenting the `<to_mc>` port (dependency bumps, API migrations, Mixin/AW/AT updates, datagen/resource updates, fixes).
   - Never overwrite a lowercase `changelog.md` store banner file used by `gradle/scripts/publishing.gradle`.
2. **Verify CI & publishing alignment:**
   - `.github/workflows/publish.yml` targets `[ "<to_mc>" ]` and `.github/workflows/test.yml` targets `[ "<to_mc>-dev" ]`.
   - `gradle.properties` has an untagged `version` and `supported_minecraft_versions=<to_mc>`.
3. `mc-mcp` `validate_hooks()` reports `0` errors and `resolve_knot_modules()` reports full Fabric/NeoForge parity.
4. `./gradlew build --no-daemon` succeeds cleanly.
5. `mc-test audit` (both loaders, server + client) and `mc-test run` (`gradle_dev` and `production`, if configured) pass with `0` failed cases and `0` unexpected Log4j2 errors.
6. Check `git -C <repo> status --short` to ensure no stray test output directories (`mc-test-results/`) or temporary files were left untracked, and verify no lingering Minecraft JVMs (`pgrep -af mc.test.rpc.port`).
7. Summarize all version bumps, CI/changelog updates, API/Mixin/AW/AT/resource changes made, and test results.
