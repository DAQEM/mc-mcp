CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE repositories (
    id SERIAL PRIMARY KEY,
    name TEXT UNIQUE NOT NULL,
    base_url TEXT NOT NULL,                 -- e.g. 'https://maven.daqem.com'
    repository_path TEXT NOT NULL DEFAULT '', -- e.g. 'releases' or 'snapshots'
    repo_type TEXT NOT NULL CHECK (repo_type IN ('reposilite', 'standard')),
    auto_index_groups JSONB NOT NULL DEFAULT '[]'::jsonb,
    auth_header TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE sources (
    id SERIAL PRIMARY KEY,
    tier TEXT NOT NULL CHECK (tier IN ('workspace', 'maven', 'vanilla')),
    origin TEXT NOT NULL,                   -- 'nomi:common' | 'com.daqem.arc:arc-common' | 'minecraft'
    version TEXT NOT NULL,                  -- 'local' | '19.0.1' | '26.4'
    repository_id INT REFERENCES repositories(id) ON DELETE SET NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'indexing', 'ready', 'failed')),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    sha256 TEXT NOT NULL DEFAULT '',
    sources_jar_path TEXT,
    binary_jar_path TEXT,
    symbol_count INT NOT NULL DEFAULT 0,
    error_message TEXT,
    indexed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (tier, origin, version)
);

CREATE TABLE profiles (
    id SERIAL PRIMARY KEY,
    slug TEXT UNIQUE NOT NULL,              -- URL-safe e.g. 'nomi-26-4'
    display_name TEXT NOT NULL,
    mc_version TEXT NOT NULL,
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    knot_config JSONB NOT NULL DEFAULT '{
      "service_loader_discovery": true,
      "platform_annotations": [],
      "module_names": ["common", "fabric", "neoforge"]
    }'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE profile_sources (
    profile_id INT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    source_id INT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    priority INT NOT NULL,                  -- 100 = workspace, 50 = maven, 10 = vanilla
    PRIMARY KEY (profile_id, source_id)
);

CREATE TABLE workspace_files (
    id BIGSERIAL PRIMARY KEY,
    source_id INT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    content TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (source_id, relative_path)
);

CREATE TABLE symbols (
    id BIGSERIAL PRIMARY KEY,
    source_id INT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    fqcn TEXT NOT NULL,
    simple_name TEXT NOT NULL,
    member_name TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('class', 'interface', 'record', 'enum', 'annotation', 'method', 'constructor', 'field')),
    signature TEXT NOT NULL,
    jvm_descriptor TEXT,
    access_flags INT,
    super_fqcn TEXT,
    interfaces JSONB NOT NULL DEFAULT '[]'::jsonb,
    annotations JSONB NOT NULL DEFAULT '[]'::jsonb,
    line_start INT,
    line_end INT,
    javadoc TEXT,
    search_vec tsvector GENERATED ALWAYS AS (
        setweight(to_tsvector('simple', coalesce(simple_name, '')), 'A') ||
        setweight(to_tsvector('simple', coalesce(member_name, '')), 'A') ||
        setweight(to_tsvector('simple', coalesce(fqcn, '')), 'B') ||
        setweight(to_tsvector('simple', coalesce(signature, '')), 'C') ||
        setweight(to_tsvector('english', coalesce(javadoc, '')), 'D')
    ) STORED
);

CREATE INDEX idx_symbols_source ON symbols (source_id);
CREATE INDEX idx_symbols_fqcn ON symbols (fqcn);
CREATE INDEX idx_symbols_source_fqcn ON symbols (source_id, fqcn);
CREATE INDEX idx_symbols_super ON symbols (super_fqcn) WHERE super_fqcn IS NOT NULL;
CREATE INDEX idx_symbols_fts ON symbols USING GIN (search_vec);
CREATE INDEX idx_symbols_fqcn_trgm ON symbols USING GIN (fqcn gin_trgm_ops);
CREATE INDEX idx_symbols_simple_trgm ON symbols USING GIN (simple_name gin_trgm_ops);

CREATE TABLE hooks (
    id BIGSERIAL PRIMARY KEY,
    source_id INT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    hook_kind TEXT NOT NULL CHECK (hook_kind IN ('mixin', 'access_widener', 'access_transformer', 'service_loader', 'loader_entrypoint')),
    loader TEXT NOT NULL CHECK (loader IN ('common', 'fabric', 'neoforge', 'unknown')),
    file_path TEXT NOT NULL,
    line INT NOT NULL DEFAULT 1,
    target_fqcn TEXT NOT NULL,
    target_member TEXT,
    target_descriptor TEXT,
    raw_spec TEXT NOT NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb
);

CREATE INDEX idx_hooks_source ON hooks (source_id);
CREATE INDEX idx_hooks_target ON hooks (target_fqcn);
CREATE INDEX idx_hooks_kind ON hooks (hook_kind);

CREATE TABLE resources (
    id BIGSERIAL PRIMARY KEY,
    source_id INT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    namespace TEXT NOT NULL,
    category TEXT NOT NULL,                 -- 'lang' | 'tags' | 'recipe' | 'loot_table' | 'model' | 'blockstate' | 'other'
    resource_path TEXT NOT NULL,
    keys JSONB NOT NULL DEFAULT '[]'::jsonb
);

CREATE INDEX idx_resources_source ON resources (source_id);
CREATE INDEX idx_resources_ns_cat ON resources (namespace, category);
CREATE INDEX idx_resources_path_trgm ON resources USING GIN (resource_path gin_trgm_ops);

CREATE TABLE jobs (
    id UUID PRIMARY KEY,
    job_type TEXT NOT NULL,                 -- 'index_minecraft' | 'index_maven' | 'sync_workspace'
    target_label TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed')),
    progress_pct SMALLINT NOT NULL DEFAULT 0,
    message TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ
);

CREATE TABLE api_tokens (
    id SERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash TEXT UNIQUE NOT NULL,        -- hex SHA-256 of raw secret
    scopes JSONB NOT NULL DEFAULT '["mcp", "api", "sync"]'::jsonb,
    last_used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    revoked_at TIMESTAMPTZ
);

INSERT INTO repositories (name, base_url, repository_path, repo_type, auto_index_groups) VALUES
    ('daqem-releases', 'https://maven.daqem.com', 'releases', 'reposilite', '["com.daqem"]'),
    ('daqem-snapshots', 'https://maven.daqem.com', 'snapshots', 'reposilite', '["com.daqem"]'),
    ('neoforge', 'https://maven.neoforged.net', 'releases', 'standard', '[]'),
    ('fabric', 'https://maven.fabricmc.net', '', 'standard', '[]')
ON CONFLICT (name) DO NOTHING;
