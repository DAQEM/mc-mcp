use mc_mcp::{
    db::{self, jobs::JobEventBus},
    engine::{diff, knot, validate},
    workers::workspace,
};
use mc_mcp_core::model::{
    ExtractedSymbol, PRIORITY_VANILLA, PRIORITY_WORKSPACE, WorkspaceFileUpsert, WorkspaceSyncPayload,
    sha256_hex,
};

#[tokio::test]
async fn validate_hooks_knot_and_diff_engines_work_accurately() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let pool = db::init_pool(&url).await.expect("init pool");
    let _bus = JobEventBus::new(16);
    let slug = format!("m3-{}", uuid::Uuid::new_v4().simple());
    let profile = db::profiles::create_profile(&pool, &slug, "M3 Engine Test", "26.4", false, None)
        .await
        .expect("create profile");

    // Seed two synthetic versions of a target library (v1 and v2) to test validate_hooks + diff_versions
    let origin = format!("test.mc:{slug}");
    let v1_src = db::sources::upsert_source(&pool, "vanilla", &origin, "1.0", None, "ready")
        .await
        .expect("v1 source");
    let v2_src = db::sources::upsert_source(&pool, "vanilla", &origin, "2.0", None, "ready")
        .await
        .expect("v2 source");

    let v1_symbols = vec![
        ExtractedSymbol {
            file_path: "net/test/Living.java".into(),
            fqcn: "net.test.Living".into(),
            simple_name: "Living".into(),
            member_name: None,
            kind: "class".into(),
            signature: "public class Living".into(),
            jvm_descriptor: Some("Lnet/test/Living;".into()),
            access_flags: Some(0x0001),
            super_fqcn: Some("java.lang.Object".into()),
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(1),
            line_end: Some(20),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/Living.java".into(),
            fqcn: "net.test.Living".into(),
            simple_name: "Living".into(),
            member_name: Some("baseHealth".into()),
            kind: "field".into(),
            signature: "protected final float baseHealth".into(),
            jvm_descriptor: Some("F".into()),
            access_flags: Some(0x0004 | 0x0010),
            super_fqcn: None,
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(5),
            line_end: Some(5),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/Player.java".into(),
            fqcn: "net.test.Player".into(),
            simple_name: "Player".into(),
            member_name: None,
            kind: "class".into(),
            signature: "public class Player extends Living".into(),
            jvm_descriptor: Some("Lnet/test/Player;".into()),
            access_flags: Some(0x0001),
            super_fqcn: Some("net.test.Living".into()),
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(1),
            line_end: Some(30),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/Player.java".into(),
            fqcn: "net.test.Player".into(),
            simple_name: "Player".into(),
            member_name: Some("tick".into()),
            kind: "method".into(),
            signature: "public void tick()".into(),
            jvm_descriptor: Some("()V".into()),
            access_flags: Some(0x0001),
            super_fqcn: None,
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(10),
            line_end: Some(15),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/Player.java".into(),
            fqcn: "net.test.Player".into(),
            simple_name: "Player".into(),
            member_name: Some("sleepCounter".into()),
            kind: "field".into(),
            signature: "private final int sleepCounter".into(),
            jvm_descriptor: Some("I".into()),
            access_flags: Some(0x0002 | 0x0010),
            super_fqcn: None,
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(4),
            line_end: Some(4),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/LegacyApi.java".into(),
            fqcn: "net.test.LegacyApi".into(),
            simple_name: "LegacyApi".into(),
            member_name: None,
            kind: "interface".into(),
            signature: "public interface LegacyApi".into(),
            jvm_descriptor: Some("Lnet/test/LegacyApi;".into()),
            access_flags: Some(0x0001 | 0x0200 | 0x0400),
            super_fqcn: None,
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(1),
            line_end: Some(10),
            javadoc: None,
        },
        ExtractedSymbol {
            file_path: "net/test/LegacyApi.java".into(),
            fqcn: "net.test.LegacyApi".into(),
            simple_name: "LegacyApi".into(),
            member_name: Some("compute".into()),
            kind: "method".into(),
            signature: "void compute()".into(),
            jvm_descriptor: Some("()V".into()),
            access_flags: Some(0x0001 | 0x0400),
            super_fqcn: None,
            interfaces: vec![],
            annotations: vec![],
            line_start: Some(3),
            line_end: Some(3),
            javadoc: None,
        },
    ];

    // v2 changes Player.tick descriptor from ()V to (I)V and removes LegacyApi
    let mut v2_symbols = v1_symbols.clone();
    v2_symbols.retain(|s| s.fqcn != "net.test.LegacyApi");
    for s in &mut v2_symbols {
        if s.fqcn == "net.test.Player" && s.member_name.as_deref() == Some("tick") {
            s.jvm_descriptor = Some("(I)V".into());
        }
    }

    db::sources::replace_source_index(&pool, v1_src.id, &v1_symbols, &[], &[])
        .await
        .expect("index v1");
    db::sources::mark_source_ready(&pool, v1_src.id, "v1", None, None, v1_symbols.len() as i32)
        .await
        .expect("ready v1");

    db::sources::replace_source_index(&pool, v2_src.id, &v2_symbols, &[], &[])
        .await
        .expect("index v2");
    db::sources::mark_source_ready(&pool, v2_src.id, "v2", None, None, v2_symbols.len() as i32)
        .await
        .expect("ready v2");

    // Attach v1 to profile
    db::profiles::attach_source_to_profile(&pool, profile.profile.id, v1_src.id, PRIORITY_VANILLA)
        .await
        .expect("attach v1");

    // Sync workspace files with valid + intentionally broken Mixins, Access Wideners, Access Transformers, and Knot services
    let mixin_java = r#"
package com.example.mod;
import net.test.Player;
import net.test.LegacyApi;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.At;

@Mixin(Player.class)
public abstract class PlayerMixin {
    @Shadow private int sleepCounter;
    @Shadow private int missingField;

    @Inject(method = "tick()V", at = @At("HEAD"))
    private void onTickOk() {}

    @Inject(method = "tick(Z)V", at = @At("HEAD"))
    private void onTickWrongDesc() {}
}
"#;

    let aw_content = r#"accessWidener v2 named
mutable field net/test/Player baseHealth F
accessible method net/test/Player tick (I)V
accessible class net/test/DoesNotExist
"#;

    let at_content = r#"public-f net.test.Player sleepCounter
public+f net.test.LegacyApi compute()V
badmod net.test.Player tick()V
"#;

    let fabric_service = "com.example.mod.fabric.FabricPlatform\n";

    workspace::process_workspace_sync(
        &pool,
        &slug,
        &WorkspaceSyncPayload {
            module: "common".into(),
            upserts: vec![WorkspaceFileUpsert {
                path: "common/src/main/java/com/example/mod/PlayerMixin.java".into(),
                sha256: sha256_hex(mixin_java.as_bytes()),
                content: mixin_java.into(),
            }],
            deletes: vec![],
        },
    )
    .await
    .expect("sync common");

    workspace::process_workspace_sync(
        &pool,
        &slug,
        &WorkspaceSyncPayload {
            module: "fabric".into(),
            upserts: vec![
                WorkspaceFileUpsert {
                    path: "fabric/src/main/resources/mod.accesswidener".into(),
                    sha256: sha256_hex(aw_content.as_bytes()),
                    content: aw_content.into(),
                },
                WorkspaceFileUpsert {
                    path: "fabric/src/main/resources/META-INF/services/com.example.mod.Platform"
                        .into(),
                    sha256: sha256_hex(fabric_service.as_bytes()),
                    content: fabric_service.into(),
                },
            ],
            deletes: vec![],
        },
    )
    .await
    .expect("sync fabric");

    workspace::process_workspace_sync(
        &pool,
        &slug,
        &WorkspaceSyncPayload {
            module: "neoforge".into(),
            upserts: vec![WorkspaceFileUpsert {
                path: "neoforge/src/main/resources/META-INF/accesstransformer.cfg".into(),
                sha256: sha256_hex(at_content.as_bytes()),
                content: at_content.into(),
            }],
            deletes: vec![],
        },
    )
    .await
    .expect("sync neoforge");

    // 1. Validate hooks
    let report = validate::validate_profile_hooks(&pool, profile.profile.id, &slug, None, None)
        .await
        .expect("validate hooks");

    // Inherited field `baseHealth F` in AW, `sleepCounter` in AT, `@Mixin(Player.class)`, `@Shadow sleepCounter`, `@Inject tick()V` should PASS (5 passed)
    assert!(
        report.passed >= 5,
        "expected >=5 passing hooks, got {} (diags: {:?})",
        report.passed,
        report.diagnostics
    );

    // Must catch:
    // - Mixin missing @Shadow field `missingField`
    // - Mixin descriptor mismatch `tick(Z)V` with suggested match `tick()V`
    // - AW descriptor mismatch `tick (I)V`
    // - AW missing target class `net.test.DoesNotExist`
    // - AT illegal `+f` on interface method `LegacyApi.compute()V`
    // - AT invalid visibility modifier `badmod`
    assert!(report.errors >= 6, "expected >=6 errors, got {} ({:?})", report.errors, report.diagnostics);
    assert!(report.diagnostics.iter().any(|d| {
        d.hook_kind == "mixin"
            && d.message.contains("missingField")
            && d.severity == "error"
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.hook_kind == "mixin"
            && d.message.contains("descriptor mismatch")
            && d.suggested_matches.iter().any(|s| s.contains("tick()V"))
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.hook_kind == "access_widener"
            && d.target_fqcn == "net.test.DoesNotExist"
            && d.severity == "error"
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.hook_kind == "access_transformer"
            && d.message.contains("Illegal '+f'")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.hook_kind == "access_transformer"
            && d.message.contains("Invalid NeoForge Access Transformer modifier")
    }));

    // 2. Knot parity report must detect `com.example.mod.Platform` has fabric impl but is missing neoforge impl
    let knot_report = knot::resolve_knot_modules(
        &pool,
        profile.profile.id,
        &slug,
        &profile.profile.knot_config,
        None,
        None,
    )
    .await
    .expect("knot report");
    let plat = knot_report
        .services
        .iter()
        .find(|s| s.service_fqcn == "com.example.mod.Platform")
        .expect("Platform service found");
    assert!(!plat.parity_ok);
    assert_eq!(plat.missing_loaders, vec!["neoforge"]);

    // 3. Diff v1 -> v2 must detect LegacyApi removal, Player.tick descriptor change, AND flag profile impacts
    let diff_report = diff::diff_source_versions(
        &pool,
        Some(profile.profile.id),
        &origin,
        "1.0",
        "2.0",
        None,
        true,
    )
    .await
    .expect("diff versions");
    assert!(diff_report.removed_types.contains(&"net.test.LegacyApi".to_string()));
    assert!(diff_report
        .changed_descriptors
        .iter()
        .any(|c| c.fqcn == "net.test.Player" && c.member_name == "tick"));
    assert!(
        !diff_report.profile_impacts.is_empty(),
        "expected profile impacts for Player.tick and LegacyApi"
    );

    // Clean up
    let _ = db::profiles::delete_profile(&pool, &slug).await;
    let _ = db::sources::delete_source(&pool, v1_src.id).await;
    let _ = db::sources::delete_source(&pool, v2_src.id).await;
    for m in ["common", "fabric", "neoforge"] {
        if let Ok(Some(s)) = db::sources::get_source_by_key(&pool, "workspace", &format!("{slug}:{m}"), "local").await {
            let _ = db::sources::delete_source(&pool, s.id).await;
        }
    }
    let _ = PRIORITY_WORKSPACE;
}
