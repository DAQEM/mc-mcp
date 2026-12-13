# `mc-mcp` Porting Playbook

Exact tool call patterns for porting Minecraft 26.x mods with `mc-mcp`.

## 1. Ensuring Target Versions & Dependencies Are Indexed

- **Vanilla Minecraft `<to_mc>`:** If `<to_mc>` is not yet indexed in `mc-mcp`, enqueue it via the Web UI (**Minecraft → Load**) or API (`POST /api/minecraft/index` with `{"version": "<to_mc>"}`). If the server runs with `LOCAL_WORKERS=false`, run `mc-mcp worker --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --once` on a workstation with JDK 25.
- **Maven dependencies (Fabric, NeoForge, Knot, UILib, YAMLConfig, ArcLib):**
  ```json
  // sync_maven_artifact
  {
    "repository_name": "daqem-releases",
    "group_id": "com.daqem.knot",
    "artifact_id": "knot-common",
    "version": "<new_version>",
    "attach_to_profile": true
  }
  ```
  Omit `version` to automatically resolve and index the latest published version. Pre-configured repositories: `daqem-releases`, `daqem-snapshots`, `neoforge`, `fabric`.

## 2. Keeping Live Local Edits Indexed (`mc-mcp watch`)

Workspace sources have priority `100` (shadowing Maven `50` and Vanilla `10`).

- Continuous watch during interactive porting:
  ```bash
  mc-mcp watch --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --profile <slug> --dir /path/to/ModRepo
  ```
- One-shot sync after an agent edits files (ideal for autonomous agents):
  ```bash
  mc-mcp watch --server "$MC_MCP_SERVER" --token "$MC_MCP_TOKEN" --profile <slug> --dir /path/to/ModRepo --once
  ```

`mc-mcp watch` auto-detects `common`, `fabric`, and `neoforge` modules and syncs `.java`, `.json`, `.toml`, `.accesswidener`, `.cfg`, and `META-INF/services/*` under `src/main/` and `src/generated/`.

## 3. Finding Every Breaking Change (`diff_versions`)

- Vanilla diff with impact cross-reference against the active profile's hooks and workspace imports:
  ```json
  // diff_versions
  {
    "origin": "minecraft",
    "from_version": "26.2",
    "to_version": "26.3",
    "package_filter": "net.minecraft.world.entity",
    "check_profile_impact": true
  }
  ```
- Upstream mod dependency diff:
  ```json
  // diff_versions
  {
    "origin": "com.daqem.arc:arc-common",
    "from_version": "19.0.1",
    "to_version": "20.0.0",
    "check_profile_impact": true
  }
  ```

## 4. Resolving Replacement APIs

1. **Locate renamed/moved classes or methods:**
   ```json
   // search_symbols
   { "query": "setWeatherParameters", "tier": "vanilla", "kind": "method", "limit": 20 }
   ```
2. **Read exact member implementation + Javadoc (low token usage):**
   ```json
   // get_source
   {
     "fqcn": "net.minecraft.server.MinecraftServer",
     "member": "setWeatherParameters"
   }
   ```
3. **Inspect exact Java 25 bytecode descriptors, flags, record components, and inherited members:**
   ```json
   // inspect_bytecode
   {
     "fqcn": "net.minecraft.world.entity.player.Player",
     "include_inherited": true
   }
   ```
4. **Check vanilla datapack/asset IDs, tags, recipes, or lang keys:**
   ```json
   // search_resources
   { "query": "mineable/pickaxe", "namespace": "minecraft", "category": "tags", "limit": 20 }
   ```

## 5. Static Validation Gates

- **Hooks (Mixins + Access Wideners + Access Transformers):**
  ```json
  // validate_hooks
  { "loader": "fabric" }
  ```
  Run with `{}` (no filter) to check `common`, `fabric`, and `neoforge` together.
- **Knot ServiceLoader & loader metadata parity:**
  ```json
  // resolve_knot_modules
  {}
  ```
