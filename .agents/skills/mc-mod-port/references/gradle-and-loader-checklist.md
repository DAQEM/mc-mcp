# Multi-Loader Gradle, Metadata & `mc-test` Porting Checklist

Verify every item below during Phase 2 of a major Minecraft 26.x port.

## 1. Gradle Properties & Version Catalog
- [ ] `minecraft_version` updated to `<to_mc>`
- [ ] `neo_form_version` updated to matching `<to_mc>` NeoForm build
- [ ] `fabric_loader_version` updated to minimum loader version supporting `<to_mc>`
- [ ] `fabric_version` (Fabric API) updated to `<version>+<to_mc>`
- [ ] `neoforge_version` updated to `<to_mc>.x.y`
- [ ] `java_version` matches target JDK (Java 25 for MC 26.x)
- [ ] Upstream mod versions updated (`knot`, `uilib`, `yamlconfig`, `arc`, etc.)
- [ ] `gradle/wrapper/gradle-wrapper.properties` updated if Fabric Loom / NeoForge ModDevGradle requires a newer Gradle version
- [ ] Plugin versions in `settings.gradle(.kts)` / root `build.gradle(.kts)` updated (`net.fabricmc.fabric-loom`, `net.neoforged.moddev`, etc.)

## 2. Fabric Metadata (`fabric/` and `testmod-fabric/`)
- [ ] `src/main/resources/fabric.mod.json`:
  - `"depends": { "minecraft": ..., "fabricloader": ..., "fabric-api": ... }`
  - `"entrypoints"` classes still exist and match `<to_mc>` signatures
  - `"accessWidener"` filename matches actual `.accesswidener` file
  - `"mixins"` entries match actual `*.mixins.json` files
- [ ] Remember Fabric Loom on unobfuscated MC 26.x uses standard `implementation` / `api` (no remap/modImplementation unless required by a specific plugin version).

## 3. NeoForge Metadata (`neoforge/` and `testmod-neoforge/`)
- [ ] `src/main/resources/META-INF/neoforge.mods.toml`:
  - `[[dependencies.<mod_id>]]` version ranges for `minecraft`, `neoforge`, and upstream mods updated
  - `[[mixins]]` configs match actual `*.mixins.json` files
  - `[[accessTransformers]]` points to `META-INF/accesstransformer.cfg` if present

## 4. Mixin Configuration (`*.mixins.json`)
- [ ] `"compatibilityLevel": "JAVA_25"` (or target Java level)
- [ ] Client-only mixins remain strictly under `"client": [...]` (never `"mixins": [...]`) so dedicated servers never classload `net.minecraft.client.*`
- [ ] `"defaultRequire": 1` preserved so missing targets fail loudly instead of silently skipping

## 5. `mc-test` Configuration (`<repo>/mc-test/config.yaml`, if present)
- [ ] `mc_version: "<to_mc>"`
- [ ] `launcher.fabric_loader_version` / `launcher.neoforge_version` (if pinned) updated
- [ ] `launcher.loader_extra_mods.fabric` (e.g., `net.fabricmc.fabric-api:fabric-api:...`, `com.daqem.knot:knot-fabric:...`) updated to `<to_mc>` versions
- [ ] `launcher.loader_extra_mods.neoforge` (e.g., `com.daqem.knot:knot-neoforge:...`) updated to `<to_mc>` versions
- [ ] `launcher.extra_mods` updated if shared jars/Maven coordinates changed
