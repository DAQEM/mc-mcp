export const TOKEN_STORAGE_KEY = 'mc_mcp_bearer_token';

export function getStoredToken(): string | null {
  return localStorage.getItem(TOKEN_STORAGE_KEY);
}

export function setStoredToken(token: string): void {
  localStorage.setItem(TOKEN_STORAGE_KEY, token.trim());
}

export function clearStoredToken(): void {
  localStorage.removeItem(TOKEN_STORAGE_KEY);
}

export class ApiClientError extends Error {
  public readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

async function apiFetch<T>(
  path: string,
  init: RequestInit = {},
  tokenOverride?: string,
): Promise<T> {
  const token = tokenOverride ?? getStoredToken();
  const headers = new Headers(init.headers);
  if (token) {
    headers.set('Authorization', `Bearer ${token}`);
  }
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }

  const resp = await fetch(path, { ...init, headers, credentials: 'same-origin' });
  if (!resp.ok) {
    let msg = `HTTP ${resp.status}`;
    try {
      const data = (await resp.json()) as { error?: string };
      if (data.error) msg = data.error;
    } catch {
      const txt = await resp.text().catch(() => '');
      if (txt) msg = txt;
    }
    throw new ApiClientError(resp.status, msg);
  }
  if (resp.status === 204) {
    return undefined as unknown as T;
  }
  return (await resp.json()) as T;
}

export interface ProfileSourceEntry {
  source_id: number;
  priority: number;
  tier: 'workspace' | 'maven' | 'vanilla' | string;
  origin: string;
  version: string;
  status: string;
  enabled: boolean;
  symbol_count: number;
  sources_jar_path: string | null;
  binary_jar_path: string | null;
}

export interface Profile {
  id: number;
  slug: string;
  display_name: string;
  mc_version: string;
  is_default: boolean;
  knot_config: {
    service_loader_discovery?: boolean;
    platform_annotations?: string[];
    module_names?: string[];
  };
  created_at: string;
  updated_at: string;
  sources: ProfileSourceEntry[];
}

export interface ClientConfigResponse {
  profile_slug: string;
  mcp_url: string;
  t3_code: Record<string, unknown>;
  zed: Record<string, unknown>;
  intellij: Record<string, unknown>;
  claude_code: Record<string, unknown>;
  watch_command: string;
}

export interface MinecraftVersion {
  id: string;
  version_type: string;
  release_time: string;
  indexed: boolean;
  status: string;
  source_id: number | null;
  symbol_count: number;
  error_message: string | null;
}

export interface Repository {
  id: number;
  name: string;
  base_url: string;
  repository_path: string;
  repo_type: 'reposilite' | 'standard';
  auto_index_groups: string[];
  has_auth: boolean;
  created_at: string;
}

export interface SourceRecord {
  id: number;
  tier: 'workspace' | 'maven' | 'vanilla';
  origin: string;
  version: string;
  repository_id: number | null;
  status: string;
  enabled: boolean;
  sha256: string;
  sources_jar_path: string | null;
  binary_jar_path: string | null;
  symbol_count: number;
  error_message: string | null;
  indexed_at: string | null;
  created_at: string;
}

export interface MavenBrowseEntry {
  name: string;
  entry_type: 'directory' | 'file';
  path: string;
  content_length: number | null;
}

export interface MavenBrowseResult {
  repository: string;
  path: string;
  entries: MavenBrowseEntry[];
}

export interface MavenVersionsResult {
  repository: string;
  group_id: string;
  artifact_id: string;
  versions: string[];
  latest: string | null;
}

export interface SymbolSearchHit {
  id: number;
  source_id: number;
  source_tier: string;
  source_origin: string;
  source_version: string;
  source_tag: string;
  priority: number;
  file_path: string;
  fqcn: string;
  simple_name: string;
  member_name: string | null;
  kind: string;
  signature: string;
  jvm_descriptor: string | null;
  access_flags: number | null;
  super_fqcn: string | null;
  interfaces: string[];
  annotations: string[];
  line_start: number | null;
  line_end: number | null;
  javadoc: string | null;
  score: number;
}

export interface SourceCodeResponse {
  fqcn: string;
  source_tag: string;
  file_path: string;
  start_line: number;
  end_line: number;
  total_lines: number;
  content: string;
  numbered_content: string;
}

export interface BytecodeMemberInfo {
  name: string;
  kind: string;
  descriptor: string;
  access_flags: number;
  modifiers: string[];
  signature: string;
  declared_in: string;
}

export interface BytecodeClassInfo {
  fqcn: string;
  internal_name: string;
  simple_name: string;
  kind: string;
  major_version: number;
  minor_version: number;
  java_version_label: string;
  access_flags: number;
  modifiers: string[];
  super_fqcn: string | null;
  interfaces: string[];
  record_components: { name: string; descriptor: string; signature: string | null }[];
  fields: BytecodeMemberInfo[];
  methods: BytecodeMemberInfo[];
}

export interface HookDiagnostic {
  severity: 'error' | 'warning';
  hook_kind: string;
  loader: string;
  file_path: string;
  line: number;
  target_fqcn: string;
  message: string;
  suggested_matches: string[];
}

export interface ValidationReport {
  profile_slug: string;
  total_hooks: number;
  passed: number;
  warnings: number;
  errors: number;
  diagnostics: HookDiagnostic[];
}

export interface KnotImplRef {
  impl_fqcn: string;
  loader: string;
  source_tag: string;
  file_path: string;
  via: string;
}

export interface KnotServiceBinding {
  service_fqcn: string;
  common_declared: boolean;
  fabric_impls: KnotImplRef[];
  neoforge_impls: KnotImplRef[];
  common_impls: KnotImplRef[];
  parity_ok: boolean;
  missing_loaders: string[];
}

export interface KnotReport {
  profile_slug: string;
  services: KnotServiceBinding[];
  entrypoints: KnotImplRef[];
  platform_annotated: KnotImplRef[];
  issues: { severity: string; loader: string; message: string; file_path: string }[];
}

export interface JobRecord {
  id: string;
  job_type: string;
  target_label: string;
  status: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';
  progress_pct: number;
  message: string;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}

export interface AuthConfig {
  oidc_enabled: boolean;
  oidc_provider_name: string | null;
  token_login_enabled: boolean;
  local_workers?: boolean;
}

export interface AuthUser {
  id: number;
  name: string;
  email: string | null;
  preferred_username: string | null;
  avatar_url: string | null;
  is_admin: boolean;
}

export interface AuthMeResponse {
  authenticated: boolean;
  auth_method?: 'oidc' | 'token';
  is_admin?: boolean;
  token_name?: string;
  scopes?: string[];
  user?: AuthUser | null;
}

export interface ApiTokenRecord {
  id: number;
  name: string;
  token_prefix: string;
  token: string | null;
  scopes: string[];
  last_used_at: string | null;
  created_at: string;
  revoked_at: string | null;
}

export const api = {
  // Auth & OIDC
  getAuthConfig: () => apiFetch<AuthConfig>('/api/auth/config'),
  getAuthMe: (tokenOverride?: string) =>
    apiFetch<AuthMeResponse>('/api/auth/me', {}, tokenOverride),
  logout: () => apiFetch<void>('/api/auth/logout', { method: 'POST' }),

  // Profiles
  listProfiles: (tokenOverride?: string) =>
    apiFetch<{ profiles: Profile[] }>('/api/profiles', {}, tokenOverride),
  createProfile: (body: {
    slug: string;
    display_name: string;
    mc_version: string;
    is_default: boolean;
  }) => apiFetch<Profile>('/api/profiles', { method: 'POST', body: JSON.stringify(body) }),
  updateProfile: (
    slug: string,
    body: { display_name?: string; mc_version?: string; is_default?: boolean },
  ) =>
    apiFetch<Profile>(`/api/profiles/${encodeURIComponent(slug)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteProfile: (slug: string) =>
    apiFetch<void>(`/api/profiles/${encodeURIComponent(slug)}`, { method: 'DELETE' }),
  cloneProfile: (
    sourceSlug: string,
    body: {
      slug: string;
      display_name: string;
      mc_version?: string;
      is_default?: boolean;
      include_workspace_sources?: boolean;
    },
  ) =>
    apiFetch<Profile>(`/api/profiles/${encodeURIComponent(sourceSlug)}/clone`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  setProfileSources: (
    slug: string,
    sources: { source_id: number; priority: number }[],
  ) =>
    apiFetch<{ profile_slug: string; sources: ProfileSourceEntry[] }>(
      `/api/profiles/${encodeURIComponent(slug)}/sources`,
      { method: 'PUT', body: JSON.stringify({ sources }) },
    ),
  getClientConfig: (slug: string) =>
    apiFetch<ClientConfigResponse>(
      `/api/profiles/${encodeURIComponent(slug)}/client-config`,
    ),

  // Minecraft
  getMinecraftManifest: (includeSnapshots: boolean) =>
    apiFetch<{ latest: { release: string; snapshot: string }; versions: MinecraftVersion[] }>(
      `/api/minecraft/manifest?include_snapshots=${includeSnapshots}`,
    ),
  indexMinecraft: (version: string, force = false) =>
    apiFetch<JobRecord>('/api/minecraft/index', {
      method: 'POST',
      body: JSON.stringify({ version, force }),
    }),
  deleteMinecraft: (version: string) =>
    apiFetch<void>(`/api/minecraft/${encodeURIComponent(version)}`, { method: 'DELETE' }),

  // Repositories & Maven & Sources
  listRepositories: () => apiFetch<{ repositories: Repository[] }>('/api/repositories'),
  createRepository: (body: {
    name: string;
    base_url: string;
    repository_path: string;
    repo_type: 'reposilite' | 'standard';
    auto_index_groups: string[];
    auth_header?: string;
  }) => apiFetch<Repository>('/api/repositories', { method: 'POST', body: JSON.stringify(body) }),
  deleteRepository: (id: number) =>
    apiFetch<void>(`/api/repositories/${id}`, { method: 'DELETE' }),
  browseMaven: (repo: string, path: string) =>
    apiFetch<MavenBrowseResult>(
      `/api/maven/browse?repo=${encodeURIComponent(repo)}&path=${encodeURIComponent(path)}`,
    ),
  listMavenVersions: (repo: string, group: string, artifact: string) =>
    apiFetch<MavenVersionsResult>(
      `/api/maven/versions?repo=${encodeURIComponent(repo)}&group=${encodeURIComponent(group)}&artifact=${encodeURIComponent(artifact)}`,
    ),
  loadMavenArtifact: (body: {
    repository_name: string;
    group_id: string;
    artifact_id: string;
    version?: string;
    profile_slugs?: string[];
    force?: boolean;
  }) => apiFetch<JobRecord>('/api/maven/load', { method: 'POST', body: JSON.stringify(body) }),
  listSources: (tier?: string) =>
    apiFetch<{ sources: SourceRecord[] }>(
      tier ? `/api/sources?tier=${encodeURIComponent(tier)}` : '/api/sources',
    ),
  patchSource: (id: number, enabled: boolean) =>
    apiFetch<SourceRecord>(`/api/sources/${id}`, {
      method: 'PATCH',
      body: JSON.stringify({ enabled }),
    }),
  deleteSource: (id: number) => apiFetch<void>(`/api/sources/${id}`, { method: 'DELETE' }),

  // Explorer & Validator
  searchSymbols: (slug: string, q: string, tier?: string, kind?: string) => {
    const params = new URLSearchParams({ q, limit: '40' });
    if (tier) params.set('tier', tier);
    if (kind) params.set('kind', kind);
    return apiFetch<{ profile: string; results: SymbolSearchHit[] }>(
      `/api/profiles/${encodeURIComponent(slug)}/search?${params.toString()}`,
    );
  },
  getSource: (slug: string, fqcn: string, member?: string) => {
    const params = new URLSearchParams({ fqcn });
    if (member) params.set('member', member);
    return apiFetch<SourceCodeResponse>(
      `/api/profiles/${encodeURIComponent(slug)}/source?${params.toString()}`,
    );
  },
  getBytecode: (slug: string, fqcn: string, includeInherited = false) =>
    apiFetch<BytecodeClassInfo>(
      `/api/profiles/${encodeURIComponent(slug)}/bytecode?fqcn=${encodeURIComponent(fqcn)}&include_inherited=${includeInherited}`,
    ),
  validateHooks: (slug: string, loader?: string) => {
    const params = new URLSearchParams();
    if (loader) params.set('loader', loader);
    const qs = params.toString();
    return apiFetch<ValidationReport>(
      `/api/profiles/${encodeURIComponent(slug)}/validate${qs ? `?${qs}` : ''}`,
    );
  },
  resolveKnot: (slug: string, loader?: string) => {
    const params = new URLSearchParams();
    if (loader) params.set('loader', loader);
    const qs = params.toString();
    return apiFetch<KnotReport>(
      `/api/profiles/${encodeURIComponent(slug)}/knot${qs ? `?${qs}` : ''}`,
    );
  },

  // Jobs & Tokens
  listJobs: () => apiFetch<{ jobs: JobRecord[] }>('/api/jobs'),
  cancelJob: (id: string) =>
    apiFetch<JobRecord>(`/api/jobs/${encodeURIComponent(id)}/cancel`, { method: 'POST' }),
  cancelAllJobs: () =>
    apiFetch<{ cancelled_count: number; jobs: JobRecord[] }>('/api/jobs/cancel-all', {
      method: 'POST',
    }),
  retryJob: (id: string, force = true) =>
    apiFetch<JobRecord>(`/api/jobs/${encodeURIComponent(id)}/retry`, {
      method: 'POST',
      body: JSON.stringify({ force }),
    }),
  listTokens: () => apiFetch<{ tokens: ApiTokenRecord[] }>('/api/tokens'),
  createToken: (name: string, scopes: string[]) =>
    apiFetch<{ token: ApiTokenRecord; secret: string }>('/api/tokens', {
      method: 'POST',
      body: JSON.stringify({ name, scopes }),
    }),
  revokeToken: (id: number) => apiFetch<void>(`/api/tokens/${id}`, { method: 'DELETE' }),
};

export function subscribeJobStream(
  onSnapshot: (jobs: JobRecord[]) => void,
  onJobUpdate: (job: JobRecord) => void,
): () => void {
  const token = getStoredToken();
  const streamUrl = token
    ? `/api/jobs/stream?token=${encodeURIComponent(token)}`
    : '/api/jobs/stream';
  const es = new EventSource(streamUrl);
  es.addEventListener('snapshot', (ev) => {
    try {
      const jobs = JSON.parse((ev as MessageEvent<string>).data) as JobRecord[];
      onSnapshot(jobs);
    } catch {
      // ignore malformed event
    }
  });
  es.addEventListener('job', (ev) => {
    try {
      const job = JSON.parse((ev as MessageEvent<string>).data) as JobRecord;
      onJobUpdate(job);
    } catch {
      // ignore malformed event
    }
  });
  return () => es.close();
}
