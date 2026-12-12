use mc_mcp::db::{self, jobs::JobEventBus};
use mc_mcp::workers::{
    WorkerPool,
    maven::{self, MavenIndexRequest},
    minecraft,
};
use std::path::PathBuf;

#[tokio::test]
async fn maven_daqem_arc_common_indexes_and_skips_on_second_run() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let pool = db::init_pool(&url).await.expect("init pool");
    let bus = JobEventBus::new(64);
    let data_dir = PathBuf::from("/tmp/mc-mcp-test-data");
    let worker = WorkerPool::new(pool.clone(), bus.clone(), data_dir, "2G".into(), 2)
        .expect("worker pool");

    // 1. Test Reposilite browse & version listing
    let repo = db::sources::get_repository_by_name(&pool, "daqem-releases")
        .await
        .expect("get repo")
        .expect("daqem-releases seeded");
    let browse = maven::browse_repository(&worker.http, &repo, "com/daqem/arc")
        .await
        .expect("browse daqem-releases");
    assert!(browse.entries.iter().any(|e| e.name == "arc-common"));

    let versions = maven::list_artifact_versions(&worker.http, &repo, "com.daqem.arc", "arc-common")
        .await
        .expect("list versions");
    assert!(versions.versions.contains(&"19.0.1".to_string()));

    // 2. First run: fetch, cache, and index com.daqem.arc:arc-common:19.0.1 (force = true to test full pipeline)
    let req = MavenIndexRequest {
        repository_name: "daqem-releases".into(),
        group_id: "com.daqem.arc".into(),
        artifact_id: "arc-common".into(),
        version: Some("19.0.1".into()),
        profile_slugs: vec![],
        force: true,
    };
    let job1 = db::jobs::create_job(&pool, &bus, "index_maven", "arc-common:19.0.1", "test1")
        .await
        .expect("job1");
    let (src1, skipped1) = maven::run_maven_index(&worker, job1.id, &req)
        .await
        .expect("first maven index");
    assert!(!skipped1);
    assert_eq!(src1.status, "ready");
    assert!(src1.symbol_count > 100, "expected >100 symbols, got {}", src1.symbol_count);
    assert!(src1.sources_jar_path.is_some());

    let sym_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM symbols WHERE source_id = $1")
            .bind(src1.id)
            .fetch_one(&pool)
            .await
            .expect("count symbols");
    let hook_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM hooks WHERE source_id = $1")
            .bind(src1.id)
            .fetch_one(&pool)
            .await
            .expect("count hooks");
    let res_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM resources WHERE source_id = $1")
            .bind(src1.id)
            .fetch_one(&pool)
            .await
            .expect("count resources");

    eprintln!(
        "arc-common 19.0.1 indexed: {} symbols, {} hooks, {} resources",
        sym_count, hook_count, res_count
    );
    assert!(sym_count > 100);
    // Verify AST + bytecode merge worked (has both jvm_descriptor and line_start)
    let enriched_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM symbols WHERE source_id = $1 AND jvm_descriptor IS NOT NULL AND line_start IS NOT NULL",
    )
    .bind(src1.id)
    .fetch_one(&pool)
    .await
    .expect("count enriched");
    assert!(enriched_count > 50, "expected >50 merged bytecode+AST symbols, got {enriched_count}");

    // 3. Second run with force = false should skip re-indexing due to matching SHA-256
    let req2 = MavenIndexRequest { force: false, ..req };
    let job2 = db::jobs::create_job(&pool, &bus, "index_maven", "arc-common:19.0.1", "test2")
        .await
        .expect("job2");
    let (src2, skipped2) = maven::run_maven_index(&worker, job2.id, &req2)
        .await
        .expect("second maven index");
    assert!(skipped2, "expected second run to skip re-indexing on matching SHA-256");
    assert_eq!(src2.sha256, src1.sha256);
}

#[tokio::test]
async fn minecraft_26_x_indexes_end_to_end() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    if std::env::var("RUN_MINECRAFT_INDEX_TEST").ok().as_deref() != Some("1") {
        return;
    }
    let pool = db::init_pool(&url).await.expect("init pool");
    let bus = JobEventBus::new(64);
    let data_dir = PathBuf::from("/tmp/mc-mcp-test-data");
    let worker = WorkerPool::new(pool.clone(), bus.clone(), data_dir, "4G".into(), 2)
        .expect("worker pool");

    let job = db::jobs::create_job(&pool, &bus, "index_minecraft", "minecraft:26.4", "test mc")
        .await
        .expect("create mc job");
    let src = minecraft::run_minecraft_index(&worker, job.id, "26.4", false)
        .await
        .expect("index minecraft 26.4");
    assert_eq!(src.status, "ready");
    assert!(
        src.symbol_count > 10_000,
        "expected >10k symbols for Minecraft 26.4, got {}",
        src.symbol_count
    );

    // Verify non-empty Java 25 descriptors and decompiled source lines
    let with_desc_and_lines: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM symbols WHERE source_id = $1 AND jvm_descriptor IS NOT NULL AND line_start IS NOT NULL",
    )
    .bind(src.id)
    .fetch_one(&pool)
    .await
    .expect("count mc enriched");
    eprintln!(
        "Minecraft 26.4 indexed: {} total symbols, {} with descriptors+lines",
        src.symbol_count, with_desc_and_lines
    );
    assert!(with_desc_and_lines > 5_000);

    // Verify we can read a real decompiled source file from client-sources.jar
    let sources_jar = PathBuf::from(src.sources_jar_path.expect("sources_jar_path"));
    let level_src = mc_mcp::workers::read_zip_entry_string(
        &sources_jar,
        "net/minecraft/world/level/Level.java",
    )
    .expect("read Level.java")
    .expect("Level.java exists in client-sources.jar");
    assert!(level_src.contains("class Level"));
}
