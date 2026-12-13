---
name: mc-port-impact
description: >-
  Analyze breaking API, bytecode, Mixin, Access Widener, Access Transformer,
  Knot ServiceLoader, and datapack/asset changes between two Minecraft 26.x
  versions (e.g. 26.2 to 26.3) for a mod repository using `mc-mcp`, without
  editing mod code. Use this skill when the user asks what broke in a new
  Minecraft version, wants a pre-port impact report, or wants to estimate
  porting effort before modifying files.
---

# Pre-Port Breaking-Change & Impact Analysis (`mc-mcp`)

Produce an exact, file-by-file migration plan before touching a single line of mod code. Do **not** modify repository files in this skill.

## Step 1: Confirm Target Profile & Sync Current Workspace

1. Inspect `<repo>/gradle.properties`, `.github/workflows/*.yml`, and whether `<repo>/CHANGELOG.md` exists to identify:
   - Current `minecraft_version` (`<from_mc>`), `version`, `supported_minecraft_versions`, and `mod_id`
   - Current loader and library versions (`fabric_loader_version`, `fabric_version`, `neoforge_version`, `knot`, `uilib`, `yamlconfig`, `arc`, etc.)
   - Hardcoded `<from_mc>` branch triggers in `.github/workflows/` (e.g., `publish.yml` → `<from_mc>`, `test.yml` → `<from_mc>-dev`)
   - Whether `CHANGELOG.md` already exists or needs to be created and backfilled from git history
2. Verify the active `mc-mcp` profile targets `<to_mc>` (and that both `<from_mc>` and `<to_mc>` vanilla versions are indexed on the `mc-mcp` server).
   - If the mod depends on updated Maven libraries for `<to_mc>`, index and attach them first using `sync_maven_artifact`:
     ```json
     {
       "repository_name": "daqem-releases",
       "group_id": "com.daqem.knot",
       "artifact_id": "knot-common",
       "attach_to_profile": true
     }
     ```
3. Sync the mod's current `common/`, `fabric/`, and `neoforge/` sources into the active `mc-mcp` profile (priority `100`, shadowing published Maven jars):
   ```bash
   mc-mcp watch --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --profile <target-profile-slug> --dir /path/to/ModRepo --once
   ```

## Step 2: Diff Minecraft & Dependency Versions

1. Run `diff_versions` for vanilla Minecraft with profile impact analysis enabled:
   ```json
   {
     "origin": "minecraft",
     "from_version": "26.2",
     "to_version": "26.3",
     "check_profile_impact": true
   }
   ```
   - If the response is large, scope follow-up calls with `package_filter` for the packages the mod imports (e.g., `net.minecraft.client.gui`, `net.minecraft.world.entity`, `net.minecraft.server`, `net.minecraft.network`).
2. Run `diff_versions` for every upgraded Maven dependency (`origin: "<group>:<artifact>"`, e.g., `com.daqem.knot:knot-common`) with `check_profile_impact: true`.

## Step 3: Validate Mixins, Access Wideners, Access Transformers & Knot

1. Run `validate_hooks` against the `<to_mc>` profile across all loaders:
   ```json
   {}
   ```
   - Capture every `error` and `warning` across `mixin`, `access_widener`, and `access_transformer` hooks, including `suggested_matches`.
2. Run `resolve_knot_modules` to check `META-INF/services/*` parity and loader metadata references (`fabric.mod.json`, `META-INF/neoforge.mods.toml`, `*.mixins.json`):
   ```json
   {}
   ```

## Step 4: Inspect Replacements & Resource Schema Changes

1. For every broken class or member found in Steps 2–3, inspect the exact `<to_mc>` API before proposing a fix:
   - `search_symbols` (`tier: "vanilla"` or `"maven"`) to find renamed/relocated types or methods.
   - `inspect_bytecode` (`include_inherited: true`) to get exact Java 25 JVM descriptors and access flags.
   - `get_source` (`member: "<name>"`) to read the actual decompiled `<to_mc>` implementation.
2. If the mod ships data/assets (tags, recipes, loot tables, models, blockstates, lang overrides), check vanilla changes with `search_resources` (`namespace: "minecraft"`, `category: "tags" | "recipe" | "loot_table" | "model" | "blockstate" | "lang"`).

## Step 5: Emit Structured Migration Report

Present a concise, actionable report grouped by severity:
1. **Dependency, CI & Release Bumps:** `gradle.properties` (`version`, `supported_minecraft_versions`, loader/plugin/upstream mod versions), `.github/workflows/*.yml` branch updates (`<to_mc>` / `<to_mc>-dev`), and `CHANGELOG.md` status (update vs. full git-history backfill).
2. **Broken Hooks (`validate_hooks`):** file, line, old target/descriptor, and verified `<to_mc>` replacement from `inspect_bytecode`.
3. **Impacted Java Files (`diff_versions.profile_impacts`):** removed types, changed method/constructor descriptors, visibility regressions, and concrete replacement signatures from `get_source`.
4. **Knot & Loader Metadata Issues (`resolve_knot_modules`):** missing Fabric/NeoForge bindings or config paths.
5. **Resource / Datapack Changes:** broken vanilla tag IDs, recipe/loot formats, or asset paths.
6. **Manual Runtime Checks:** `@At(target = ...)` bytecode call sites inside Mixin bodies (verified at runtime by `mc-test audit` since static hook checks only validate method/member selectors).
