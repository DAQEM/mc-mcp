use mc_mcp::db;
use mc_mcp_core::model::{ExtractedSymbol, PRIORITY_MAVEN, PRIORITY_WORKSPACE};

#[tokio::test]
async fn migrations_and_priority_shadowing_work() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let pool = db::init_pool(&url).await.expect("init pool & migrate");
    db::health_check(&pool).await.expect("health check");

    // Seed repositories should exist
    let repos = db::sources::list_repositories(&pool)
        .await
        .expect("list repos");
    assert!(repos.iter().any(|r| r.name == "daqem-releases"));
    assert!(repos.iter().any(|r| r.name == "daqem-snapshots"));
    assert!(repos.iter().any(|r| r.name == "neoforge"));
    assert!(repos.iter().any(|r| r.name == "fabric"));

    // Create a profile + two sources (maven + workspace) defining the same FQCN
    let slug = format!("test-m1-{}", uuid::Uuid::new_v4().simple());
    let profile = db::profiles::create_profile(&pool, &slug, "Test M1", "26.4", false, None)
        .await
        .expect("create profile");

    let maven_src = db::sources::upsert_source(
        &pool,
        "maven",
        &format!("com.example:{slug}"),
        "1.0.0",
        None,
        "ready",
    )
    .await
    .expect("upsert maven source");
    let ws_src = db::sources::upsert_source(
        &pool,
        "workspace",
        &format!("{slug}:common"),
        "local",
        None,
        "ready",
    )
    .await
    .expect("upsert workspace source");

    let fqcn = format!("com.example.{slug}.DemoService");
    let maven_sym = ExtractedSymbol {
        file_path: "com/example/DemoService.java".into(),
        fqcn: fqcn.clone(),
        simple_name: "DemoService".into(),
        member_name: None,
        kind: "class".into(),
        signature: "public class DemoService".into(),
        jvm_descriptor: None,
        access_flags: Some(1),
        super_fqcn: None,
        interfaces: vec![],
        annotations: vec![],
        line_start: Some(1),
        line_end: Some(10),
        javadoc: Some("Published maven version".into()),
    };
    let ws_sym = ExtractedSymbol {
        javadoc: Some("Uncommitted workspace version".into()),
        ..maven_sym.clone()
    };

    db::sources::replace_source_index(&pool, maven_src.id, &[maven_sym], &[], &[])
        .await
        .expect("index maven");
    db::sources::mark_source_ready(&pool, maven_src.id, "aaa", None, None, 1)
        .await
        .expect("mark maven ready");

    db::sources::replace_source_index(&pool, ws_src.id, &[ws_sym], &[], &[])
        .await
        .expect("index ws");
    db::sources::mark_source_ready(&pool, ws_src.id, "bbb", None, None, 1)
        .await
        .expect("mark ws ready");

    db::profiles::set_profile_sources(
        &pool,
        profile.profile.id,
        &[
            (maven_src.id, PRIORITY_MAVEN),
            (ws_src.id, PRIORITY_WORKSPACE),
        ],
    )
    .await
    .expect("attach sources");

    let hits = db::search::search_symbols(&pool, profile.profile.id, &fqcn, None, None, None, 10)
        .await
        .expect("search symbols");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source_tier, "workspace");
    assert_eq!(
        hits[0].javadoc.as_deref(),
        Some("Uncommitted workspace version")
    );

    // Clone profile (excluding workspace sources, and including workspace sources)
    let clone_no_ws_slug = format!("{slug}-clone-no-ws");
    let cloned_no_ws = db::profiles::clone_profile(
        &pool,
        &slug,
        &clone_no_ws_slug,
        "Test M1 Clone No WS",
        None,
        false,
        false,
    )
    .await
    .expect("clone profile without workspace")
    .expect("source profile exists");
    assert_eq!(cloned_no_ws.profile.mc_version, "26.4");
    assert_eq!(cloned_no_ws.sources.len(), 1);
    assert_eq!(cloned_no_ws.sources[0].source_id, maven_src.id);

    let clone_all_slug = format!("{slug}-clone-all");
    let cloned_all = db::profiles::clone_profile(
        &pool,
        &slug,
        &clone_all_slug,
        "Test M1 Clone All",
        None,
        false,
        true,
    )
    .await
    .expect("clone profile with workspace")
    .expect("source profile exists");
    assert_eq!(cloned_all.sources.len(), 2);

    // Token creation, plaintext retrieval, verification, and revocation
    let (tok_rec, raw) = db::tokens::create_token(&pool, "m1-test", &["mcp".into()])
        .await
        .expect("create token");
    assert_eq!(tok_rec.token.as_deref(), Some(raw.as_str()));
    let listed = db::tokens::list_tokens(&pool).await.expect("list tokens");
    let found = listed.iter().find(|t| t.id == tok_rec.id).expect("token listed");
    assert_eq!(found.token.as_deref(), Some(raw.as_str()));
    let verified = db::tokens::verify_token(&pool, &raw, "mcp")
        .await
        .expect("verify token");
    assert!(verified.is_some());
    let wrong_scope = db::tokens::verify_token(&pool, &raw, "sync")
        .await
        .expect("verify wrong scope");
    assert!(wrong_scope.is_none());
    assert!(db::tokens::revoke_token(&pool, tok_rec.id).await.expect("revoke"));
    assert!(
        db::tokens::verify_token(&pool, &raw, "mcp")
            .await
            .expect("verify after revoke")
            .is_none()
    );

    // Clean up test rows
    db::profiles::delete_profile(&pool, &clone_no_ws_slug)
        .await
        .expect("delete cloned no-ws profile");
    db::profiles::delete_profile(&pool, &clone_all_slug)
        .await
        .expect("delete cloned all profile");
    db::profiles::delete_profile(&pool, &slug).await.expect("delete profile");
    db::sources::delete_source(&pool, maven_src.id).await.expect("delete maven");
    db::sources::delete_source(&pool, ws_src.id).await.expect("delete ws");
}
