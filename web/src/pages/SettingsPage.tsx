import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus, Trash2, Key, Copy, Check, Shield, Square, RotateCcw } from 'lucide-react';
import { api, type AuthMeResponse, type JobRecord } from '../api/client';
import { StatusBadge } from './ProfilesPage';
import { UserAvatar } from '../components/UserAvatar';

interface SettingsPageProps {
  jobs: JobRecord[];
  authMe?: AuthMeResponse;
  oidcProviderName?: string;
}

export function SettingsPage({ jobs, authMe, oidcProviderName = 'OIDC' }: SettingsPageProps) {
  const qc = useQueryClient();

  // Repository form
  const [repoName, setRepoName] = useState('');
  const [repoUrl, setRepoUrl] = useState('');
  const [repoPath, setRepoPath] = useState('releases');
  const [repoType, setRepoType] = useState<'reposilite' | 'standard'>('reposilite');

  // Token form
  const [tokenName, setTokenName] = useState('');
  const [scopes, setScopes] = useState<string[]>(['mcp', 'api', 'sync']);
  const [createdSecret, setCreatedSecret] = useState<string | null>(null);
  const [copiedSecret, setCopiedSecret] = useState(false);
  const [copiedTokenId, setCopiedTokenId] = useState<number | null>(null);

  const reposQuery = useQuery({
    queryKey: ['repositories'],
    queryFn: () => api.listRepositories(),
  });
  const tokensQuery = useQuery({
    queryKey: ['tokens'],
    queryFn: () => api.listTokens(),
  });

  const addRepoMutation = useMutation({
    mutationFn: () =>
      api.createRepository({
        name: repoName.trim(),
        base_url: repoUrl.trim(),
        repository_path: repoPath.trim(),
        repo_type: repoType,
        auto_index_groups: [],
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['repositories'] });
      setRepoName('');
      setRepoUrl('');
    },
  });

  const delRepoMutation = useMutation({
    mutationFn: (id: number) => api.deleteRepository(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['repositories'] }),
  });

  const createTokenMutation = useMutation({
    mutationFn: () => api.createToken(tokenName.trim(), scopes),
    onSuccess: (res) => {
      qc.invalidateQueries({ queryKey: ['tokens'] });
      setCreatedSecret(res.secret);
      setTokenName('');
    },
  });

  const revokeTokenMutation = useMutation({
    mutationFn: (id: number) => api.revokeToken(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['tokens'] }),
  });

  const cancelJobMutation = useMutation({
    mutationFn: (id: string) => api.cancelJob(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const cancelAllJobsMutation = useMutation({
    mutationFn: () => api.cancelAllJobs(),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const retryJobMutation = useMutation({
    mutationFn: (id: string) => api.retryJob(id, true),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const hasActiveJobs = jobs.some((j) => j.status === 'queued' || j.status === 'running');

  const toggleScope = (s: string) => {
    setScopes((prev) => (prev.includes(s) ? prev.filter((x) => x !== s) : [...prev, s]));
  };

  const currentUser = authMe?.user ?? null;

  return (
    <div className="p-5 max-w-6xl mx-auto space-y-8">
      {/* Signed-in Account (OIDC) */}
      {currentUser && (
        <section className="space-y-3">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            Account
          </h2>
          <div className="border border-zinc-800 bg-zinc-900/40 p-4 flex flex-wrap items-center justify-between gap-4">
            <div className="flex items-center gap-3.5 min-w-0">
              <UserAvatar
                name={currentUser.name}
                avatarUrl={currentUser.avatar_url}
                size="lg"
              />
              <div className="min-w-0 space-y-0.5">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-sm font-semibold text-zinc-100 truncate">
                    {currentUser.name}
                  </span>
                  {currentUser.is_admin && (
                    <span className="inline-flex items-center gap-1 px-1.5 py-0.5 text-[10px] font-mono uppercase tracking-wider border border-emerald-500/40 bg-emerald-950/40 text-emerald-300">
                      <Shield className="w-2.5 h-2.5" />
                      Admin
                    </span>
                  )}
                  <span className="px-1.5 py-0.5 text-[10px] font-mono border border-zinc-700 bg-zinc-900 text-zinc-400">
                    {oidcProviderName}
                  </span>
                </div>
                {currentUser.email && (
                  <p className="text-xs font-mono text-zinc-400 truncate">
                    {currentUser.email}
                  </p>
                )}
                {currentUser.preferred_username &&
                  currentUser.preferred_username !== currentUser.name && (
                    <p className="text-[11px] font-mono text-zinc-500 truncate">
                      @{currentUser.preferred_username}
                    </p>
                  )}
              </div>
            </div>
            <p className="text-[11px] text-zinc-500 max-w-xs">
              Signed in with full admin privileges. Create scoped API &amp; MCP tokens below for your agents and CLI watcher.
            </p>
          </div>
        </section>
      )}

      {/* Maven Repositories */}
      <section className="space-y-3">
        <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
          Maven Repositories
        </h2>
        <div className="border border-zinc-800 overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
              <tr>
                <th className="py-2 px-3 font-medium">Name</th>
                <th className="py-2 px-3 font-medium">Base URL</th>
                <th className="py-2 px-3 font-medium">Path</th>
                <th className="py-2 px-3 font-medium">Type</th>
                <th className="py-2 px-3 font-medium text-right">Action</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70 font-mono">
              {(reposQuery.data?.repositories ?? []).map((r) => (
                <tr key={r.id}>
                  <td className="py-2 px-3 text-zinc-200">{r.name}</td>
                  <td className="py-2 px-3 text-zinc-400">{r.base_url}</td>
                  <td className="py-2 px-3 text-zinc-500">{r.repository_path || '/'}</td>
                  <td className="py-2 px-3 text-emerald-300">{r.repo_type}</td>
                  <td className="py-2 px-3 text-right">
                    <button
                      type="button"
                      onClick={() => delRepoMutation.mutate(r.id)}
                      className="text-rose-400 hover:text-rose-300"
                    >
                      <Trash2 className="w-3.5 h-3.5 inline" />
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            addRepoMutation.mutate();
          }}
          className="grid grid-cols-1 md:grid-cols-5 gap-2 text-xs"
        >
          <input
            required
            value={repoName}
            onChange={(e) => setRepoName(e.target.value)}
            placeholder="name (e.g. my-maven)"
            className="px-2.5 py-1.5 font-mono bg-zinc-900 border border-zinc-800 text-zinc-100"
          />
          <input
            required
            value={repoUrl}
            onChange={(e) => setRepoUrl(e.target.value)}
            placeholder="https://maven.example.com"
            className="md:col-span-2 px-2.5 py-1.5 font-mono bg-zinc-900 border border-zinc-800 text-zinc-100"
          />
          <input
            value={repoPath}
            onChange={(e) => setRepoPath(e.target.value)}
            placeholder="releases"
            className="px-2.5 py-1.5 font-mono bg-zinc-900 border border-zinc-800 text-zinc-100"
          />
          <div className="flex gap-2">
            <select
              value={repoType}
              onChange={(e) => setRepoType(e.target.value as 'reposilite' | 'standard')}
              className="flex-1 px-2 py-1.5 font-mono bg-zinc-900 border border-zinc-800 text-zinc-200"
            >
              <option value="reposilite">reposilite</option>
              <option value="standard">standard</option>
            </select>
            <button
              type="submit"
              className="inline-flex items-center gap-1 px-3 py-1.5 bg-emerald-600 text-zinc-950 font-medium hover:bg-emerald-500"
            >
              <Plus className="w-3 h-3" /> Add
            </button>
          </div>
        </form>
      </section>

      {/* API Tokens */}
      <section className="space-y-3">
        <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
          API & MCP Bearer Tokens
        </h2>

        {createdSecret && (
          <div className="p-3 border border-emerald-500/40 bg-emerald-950/20 text-xs space-y-1.5">
            <div className="text-emerald-300 font-medium">
              Token created — you can also copy it anytime from the list below:
            </div>
            <div className="flex items-center gap-2">
              <code className="flex-1 p-1.5 bg-zinc-950 border border-zinc-800 font-mono text-zinc-100 break-all">
                {createdSecret}
              </code>
              <button
                type="button"
                onClick={() => {
                  void navigator.clipboard.writeText(createdSecret);
                  setCopiedSecret(true);
                  setTimeout(() => setCopiedSecret(false), 1500);
                }}
                className="px-2.5 py-1.5 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 inline-flex items-center gap-1"
              >
                {copiedSecret ? <Check className="w-3.5 h-3.5 text-emerald-400" /> : <Copy className="w-3.5 h-3.5" />}
                Copy
              </button>
            </div>
          </div>
        )}

        <form
          onSubmit={(e) => {
            e.preventDefault();
            createTokenMutation.mutate();
          }}
          className="flex flex-wrap items-center gap-3 text-xs"
        >
          <input
            required
            value={tokenName}
            onChange={(e) => setTokenName(e.target.value)}
            placeholder="Token label (e.g. workstation-zed)"
            className="w-64 px-2.5 py-1.5 bg-zinc-900 border border-zinc-800 text-zinc-100"
          />
          {(['mcp', 'api', 'sync'] as const).map((s) => (
            <label key={s} className="inline-flex items-center gap-1.5 font-mono text-zinc-300">
              <input
                type="checkbox"
                checked={scopes.includes(s)}
                onChange={() => toggleScope(s)}
              />
              {s}
            </label>
          ))}
          <button
            type="submit"
            disabled={createTokenMutation.isPending || scopes.length === 0}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 bg-emerald-600 text-zinc-950 font-medium hover:bg-emerald-500 disabled:opacity-50"
          >
            <Key className="w-3 h-3" /> Generate Token
          </button>
        </form>

        <div className="border border-zinc-800 overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
              <tr>
                <th className="py-2 px-3 font-medium">Name</th>
                <th className="py-2 px-3 font-medium">Prefix</th>
                <th className="py-2 px-3 font-medium">Scopes</th>
                <th className="py-2 px-3 font-medium">Last Used</th>
                <th className="py-2 px-3 font-medium">Status</th>
                <th className="py-2 px-3 font-medium text-right">Action</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70 font-mono">
              {(tokensQuery.data?.tokens ?? []).map((t) => (
                <tr key={t.id}>
                  <td className="py-2 px-3 font-sans text-zinc-200">{t.name}</td>
                  <td className="py-2 px-3 text-zinc-400">{t.token_prefix}…</td>
                  <td className="py-2 px-3 text-emerald-300">{t.scopes.join(', ')}</td>
                  <td className="py-2 px-3 text-zinc-500">
                    {t.last_used_at ? t.last_used_at.slice(0, 19).replace('T', ' ') : 'never'}
                  </td>
                  <td className="py-2 px-3">
                    {t.revoked_at ? (
                      <span className="text-rose-400">revoked</span>
                    ) : (
                      <span className="text-emerald-400">active</span>
                    )}
                  </td>
                  <td className="py-2 px-3 text-right">
                    <div className="inline-flex items-center gap-2 font-sans">
                      {t.token ? (
                        <button
                          type="button"
                          onClick={() => {
                            void navigator.clipboard.writeText(t.token!);
                            setCopiedTokenId(t.id);
                            setTimeout(() => setCopiedTokenId((curr) => (curr === t.id ? null : curr)), 1500);
                          }}
                          className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-zinc-700 text-zinc-200 hover:bg-zinc-800"
                          title="Copy full API token"
                        >
                          {copiedTokenId === t.id ? (
                            <>
                              <Check className="w-3 h-3 text-emerald-400" /> Copied
                            </>
                          ) : (
                            <>
                              <Copy className="w-3 h-3" /> Copy
                            </>
                          )}
                        </button>
                      ) : (
                        <span
                          className="text-[11px] text-zinc-600"
                          title="Created before key copying was enabled — generate a new token to copy it"
                        >
                          legacy
                        </span>
                      )}
                      {!t.revoked_at && (
                        <button
                          type="button"
                          onClick={() => revokeTokenMutation.mutate(t.id)}
                          className="text-rose-400 hover:underline"
                        >
                          Revoke
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
              {(tokensQuery.data?.tokens.length ?? 0) === 0 && (
                <tr>
                  <td colSpan={6} className="py-6 text-center font-sans text-zinc-500">
                    No scoped tokens created yet. Generate a token above for your MCP agents or watcher CLI.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </section>

      {/* Jobs History Log */}
      <section className="space-y-3">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            Indexing Jobs Log (Live SSE)
          </h2>
          {hasActiveJobs && (
            <button
              type="button"
              disabled={cancelAllJobsMutation.isPending}
              onClick={() => cancelAllJobsMutation.mutate()}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 text-xs border border-rose-500/40 bg-rose-950/30 text-rose-300 hover:bg-rose-950/60 disabled:opacity-50"
            >
              <Square className="w-3 h-3 fill-current" /> Stop All Active
            </button>
          )}
        </div>
        <div className="border border-zinc-800 overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
              <tr>
                <th className="py-2 px-3 font-medium">Type</th>
                <th className="py-2 px-3 font-medium">Target</th>
                <th className="py-2 px-3 font-medium">Status</th>
                <th className="py-2 px-3 font-medium">Progress</th>
                <th className="py-2 px-3 font-medium">Message</th>
                <th className="py-2 px-3 font-medium text-right">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70">
              {jobs.map((j) => {
                const isActive = j.status === 'queued' || j.status === 'running';
                const canRestart =
                  j.job_type === 'index_minecraft' || j.job_type === 'index_maven';
                return (
                  <tr key={j.id}>
                    <td className="py-2 px-3 font-mono text-zinc-400">{j.job_type}</td>
                    <td className="py-2 px-3 font-mono text-zinc-200">{j.target_label}</td>
                    <td className="py-2 px-3">
                      <StatusBadge status={j.status} />
                    </td>
                    <td className="py-2 px-3 font-mono text-zinc-300">{j.progress_pct}%</td>
                    <td className="py-2 px-3 text-zinc-400 max-w-md truncate" title={j.message}>
                      {j.message}
                    </td>
                    <td className="py-2 px-3 text-right">
                      <div className="inline-flex items-center gap-1.5">
                        {isActive && (
                          <button
                            type="button"
                            disabled={cancelJobMutation.isPending}
                            onClick={() => cancelJobMutation.mutate(j.id)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-rose-500/40 bg-rose-500/15 text-rose-300 hover:bg-rose-500/25 disabled:opacity-40"
                            title="Stop / kill job"
                          >
                            <Square className="w-2.5 h-2.5 fill-current" /> Stop
                          </button>
                        )}
                        {canRestart && (
                          <button
                            type="button"
                            disabled={retryJobMutation.isPending}
                            onClick={() => retryJobMutation.mutate(j.id)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
                            title={isActive ? 'Kill and restart job' : 'Restart / retry job'}
                          >
                            <RotateCcw className="w-2.5 h-2.5" /> Restart
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
              {jobs.length === 0 && (
                <tr>
                  <td colSpan={6} className="py-6 text-center text-zinc-500">
                    No indexing jobs recorded yet.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
