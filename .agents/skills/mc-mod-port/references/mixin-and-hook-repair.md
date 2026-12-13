# Mixin, Access Widener, Access Transformer & Knot Repair Patterns

Use `mc-mcp` (`validate_hooks`, `inspect_bytecode`, `get_source`, `resolve_knot_modules`) alongside `mc-test audit` (`MixinEnvironment.audit()`) to fix hook breakages cleanly.

## 1. Repairing Mixins

### Method / Constructor Selector Mismatch (`@Inject`, `@Redirect`, `@ModifyArg`, `@ModifyArgs`, `@ModifyVariable`, `@ModifyConstant`, `@ModifyExpressionValue`, `@WrapOperation`, `@WrapMethod`, `@WrapWithCondition`)
1. Read `suggested_matches` from `validate_hooks()`.
2. Confirm exact descriptor via `inspect_bytecode(fqcn: "<target>", include_inherited: true)`.
3. Inspect the target method body via `get_source(fqcn: "<target>", member: "<method>")` to check:
   - Changed parameter types/order (update Mixin handler parameters before `CallbackInfo` / `CallbackInfoReturnable` / `Operation`).
   - Changed local variable types or capture indices (`@Local` / `@ModifyVariable`).
   - Changed internal call sites for `@At(value = "INVOKE", target = "...")` or `@At(value = "FIELD", target = "...")`.
4. Prefer explicit JVM descriptors on overloaded targets (e.g., `method = "tick()V"` instead of `method = "tick"`).

### `@Shadow`, `@Accessor`, and `@Invoker` Failures
- **Missing field/method:** Call `inspect_bytecode(fqcn, include_inherited: true)` — the member may have been renamed, moved to a superclass/delegate object, or turned into a Java record component.
- **Record classes:** Java 25 records have `private final` fields + zero-arg accessor methods matching the component name; check `record_components` in `inspect_bytecode`.

### Runtime-Only Mixin Failures (`mc-test audit`)
`validate_hooks()` validates class/member/method descriptors statically, but **not** bytecode instructions inside method bodies. If `mc-test audit` fails during `MixinEnvironment.audit()`:
1. Read `mixin_error` from `mc_test_audit` (or `logs/server.log` / `logs/client-*.log`).
2. Identify the failing `@At(target = "L...;method(...)...")` or `@Redirect`/`@WrapOperation` descriptor.
3. Call `get_source(fqcn, member)` on the target class in `mc-mcp` to locate the new call site, then inspect the callee's descriptor with `inspect_bytecode`.

## 2. Keeping Fabric Access Wideners & NeoForge Access Transformers in Sync

Whenever a Minecraft class, field, or method descriptor changes, update **both** loaders together:

| Change | Fabric (`*.accesswidener`, `v2 named`, slash internal names) | NeoForge (`META-INF/accesstransformer.cfg`, dot FQCNs) |
|---|---|---|
| Make class public | `accessible class net/minecraft/world/level/Level` | `public net.minecraft.world.level.Level` |
| Allow extending final class | `extendable class net/minecraft/foo/Bar` | `public-f net.minecraft.foo.Bar` |
| Make field public + non-final | `accessible field net/minecraft/foo/Bar baz I`<br>`mutable field net/minecraft/foo/Bar baz I` | `public-f net.minecraft.foo.Bar baz` |
| Make method public | `accessible method net/minecraft/foo/Bar tick ()V` | `public net.minecraft.foo.Bar tick()V` |

Rules caught by `validate_hooks()`:
- Never use `mutable` on classes/methods or `extendable` on fields in Fabric Access Wideners.
- Never use `+f` on abstract classes, interfaces, or abstract/interface methods in NeoForge Access Transformers.
- Remove redundant rules flagged as warnings (e.g., `accessible` on an already-`public` class or `mutable` on a non-`final` field).

## 3. Repairing Knot ServiceLoader Parity

When `resolve_knot_modules()` reports `parity_ok: false` or `issues`:
- Check `fabric/src/main/resources/META-INF/services/<service_fqcn>` and `neoforge/src/main/resources/META-INF/services/<service_fqcn>` to ensure both loaders register a valid implementation class.
- Verify any `fabric_access_widener_ref`, `fabric_mixin_ref`, `neoforge_mixin_ref`, or `neoforge_at_ref` warning points to an actual resource file path.
