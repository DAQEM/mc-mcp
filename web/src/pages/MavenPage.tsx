import { useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Folder,
  FileArchive,
  ChevronRight,
  Download,
  RefreshCw,
  Trash2,
  Square,
  RotateCcw,
  Search,
  X,
  Check,
} from 'lucide-react';
import { api, type JobRecord, type SourceRecord } from '../api/client';
import { StatusBadge } from './ProfilesPage';

interface MavenPageProps {
  selectedProfileSlug: string | null;
  jobs: JobRecord[];
}

export function MavenPage({ selectedProfileSlug, jobs }: MavenPageProps) {
  const qc = useQueryClient();
  const [selectedRepo, setSelectedRepo] = useState('daqem-releases');
  const [browsePath, setBrowsePath] = useState('com/daqem');
  const [searchQuery, setSearchQuery] = useState('');
  const [manualRepo, setManualRepo] = useState('daqem-releases');
  const [manualGav, setManualGav] = useState('');
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);

  const reposQuery = useQuery({
    queryKey: ['repositories'],
    queryFn: () => api.listRepositories(),
  });
  const sourcesQuery = useQuery({
    queryKey: ['sources', 'maven'],
    queryFn: () => api.listSources('maven'),
  });
  const browseQuery = useQuery({
    queryKey: ['maven-browse', selectedRepo, browsePath],
    queryFn: () => api.browseMaven(selectedRepo, browsePath),
    retry: false,
  });

  const breadcrumbs = useMemo(
    () => browsePath.split('/').filter(Boolean),
    [browsePath],
  );

  // Detect whether the currently browsed directory is a Maven artifact directory
  // (contains maven-metadata.xml and has at least group/artifact segments).
  const currentArtifact = useMemo(() => {
    const entries = browseQuery.data?.entries;
    if (!entries || breadcrumbs.length < 2) return null;
    const hasMetadata = entries.some(
      (e) => e.entry_type === 'file' && e.name === 'maven-metadata.xml',
    );
    if (!hasMetadata) return null;
    return {
      group: breadcrumbs.slice(0, -1).join('.'),
      artifact: breadcrumbs[breadcrumbs.length - 1] ?? '',
    };
  }, [browseQuery.data?.entries, breadcrumbs]);

  const versionsQuery = useQuery({
    queryKey: [
      'maven-versions',
      selectedRepo,
      currentArtifact?.group,
      currentArtifact?.artifact,
    ],
    queryFn: () =>
      api.listMavenVersions(
        selectedRepo,
        currentArtifact!.group,
        currentArtifact!.artifact,
      ),
    enabled: Boolean(currentArtifact),
    retry: false,
  });

  const loadMutation = useMutation({
    mutationFn: (body: {
      repository_name: string;
      group_id: string;
      artifact_id: string;
      version?: string;
      profile_slugs?: string[];
      force?: boolean;
    }) => api.loadMavenArtifact(body),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['profiles'] });
    },
  });

  const cancelJobMutation = useMutation({
    mutationFn: (jobId: string) => api.cancelJob(jobId),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
    },
  });

  const deleteSourceMutation = useMutation({
    mutationFn: (id: number) => api.deleteSource(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['profiles'] });
    },
  });

  const repos = reposQuery.data?.repositories ?? [];
  const mavenSources = sourcesQuery.data?.sources ?? [];

  const activeJobByKey = new Map<string, JobRecord>();
  for (const job of jobs) {
    if (
      job.job_type === 'index_maven' &&
      (job.status === 'queued' || job.status === 'running')
    ) {
      activeJobByKey.set(job.target_label, job);
    }
  }

  const indexedSourceByKey = useMemo(() => {
    const map = new Map<string, SourceRecord>();
    for (const src of mavenSources) {
      map.set(`${src.origin}:${src.version}`, src);
    }
    return map;
  }, [mavenSources]);

  // Sort version folders newest-first when browsing an artifact directory, then apply search filter
  const visibleEntries = useMemo(() => {
    const raw = browseQuery.data?.entries ?? [];
    let ordered = raw;

    if (currentArtifact && versionsQuery.data?.versions.length) {
      const rankByVersion = new Map<string, number>();
      const vers = versionsQuery.data.versions;
      for (let i = 0; i < vers.length; i++) {
        // Higher index in maven-metadata.xml = newer -> lower sort rank so newest appears first
        rankByVersion.set(vers[i]!, vers.length - 1 - i);
      }
      const dirs = raw.filter((e) => e.entry_type === 'directory');
      const files = raw.filter((e) => e.entry_type !== 'directory');
      dirs.sort((a, b) => {
        const ra = rankByVersion.get(a.name);
        const rb = rankByVersion.get(b.name);
        if (ra !== undefined && rb !== undefined) return ra - rb;
        if (ra !== undefined) return -1;
        if (rb !== undefined) return 1;
        return b.name.localeCompare(a.name, undefined, { numeric: true });
      });
      ordered = [...dirs, ...files];
    }

    const q = searchQuery.trim().toLowerCase();
    if (!q) return ordered;
    return ordered.filter((entry) => entry.name.toLowerCase().includes(q));
  }, [browseQuery.data?.entries, currentArtifact, versionsQuery.data?.versions, searchQuery]);

  const totalEntries = browseQuery.data?.entries.length ?? 0;

  const reindexSource = (src: SourceRecord) => {
    const [group_id, artifact_id] = src.origin.split(':');
    if (!group_id || !artifact_id) return;
    const repo = repos.find((r) => r.id === src.repository_id) ?? repos[0];
    if (!repo) return;
    loadMutation.mutate({
      repository_name: repo.name,
      group_id,
      artifact_id,
      version: src.version,
      profile_slugs: selectedProfileSlug ? [selectedProfileSlug] : [],
      force: true,
    });
  };

  const handleBrowseDir = (entryPath: string) => {
    setBrowsePath(entryPath);
    setSearchQuery('');
  };

  const handleManualSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const parts = manualGav.trim().split(':');
    if (parts.length < 2) return;
    const [group_id, artifact_id, version] = parts;
    if (!group_id || !artifact_id) return;
    loadMutation.mutate({
      repository_name: manualRepo,
      group_id,
      artifact_id,
      version: version || undefined,
      profile_slugs: selectedProfileSlug ? [selectedProfileSlug] : [],
    });
    setManualGav('');
  };

  const checkUpdatesForSource = async (src: SourceRecord) => {
    const [group, artifact] = src.origin.split(':');
    if (!group || !artifact) return;
    const repo = repos.find((r) => r.id === src.repository_id) ?? repos[0];
    if (!repo) return;
    try {
      const res = await api.listMavenVersions(repo.name, group, artifact);
      if (res.latest && res.latest !== src.version) {
        setUpdateMsg(
          `Update available for ${src.origin}: ${src.version} -> ${res.latest} (${repo.name})`,
        );
      } else {
        setUpdateMsg(`${src.origin}@${src.version} is up to date.`);
      }
    } catch (err) {
      setUpdateMsg(`Update check failed: ${(err as Error).message}`);
    }
  };

  return (
    <div className="grid grid-cols-1 lg:grid-cols-2 h-[calc(100vh-3rem)] divide-y lg:divide-y-0 lg:divide-x divide-zinc-800">
      {/* Left: Repository Tree Browser + Manual GAV Loader */}
      <section className="flex flex-col min-h-0 overflow-hidden">
        <div className="px-4 py-3 border-b border-zinc-800 space-y-2.5">
          <div className="flex items-center justify-between gap-2">
            <h1 className="text-sm font-semibold text-zinc-100">Repository Tree Browser</h1>
            <select
              value={selectedRepo}
              onChange={(e) => {
                setSelectedRepo(e.target.value);
                setManualRepo(e.target.value);
                setBrowsePath('');
                setSearchQuery('');
              }}
              className="px-2 py-1 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-200"
            >
              {repos.map((r) => (
                <option key={r.id} value={r.name}>
                  {r.name} ({r.repo_type})
                </option>
              ))}
            </select>
          </div>

          {/* Breadcrumb bar */}
          <div className="flex items-center flex-wrap gap-1 text-xs font-mono text-zinc-400">
            <button
              type="button"
              onClick={() => handleBrowseDir('')}
              className="hover:text-emerald-300"
            >
              /
            </button>
            {breadcrumbs.map((seg, i) => {
              const path = breadcrumbs.slice(0, i + 1).join('/');
              return (
                <span key={path} className="inline-flex items-center gap-1">
                  <ChevronRight className="w-3 h-3 text-zinc-600" />
                  <button
                    type="button"
                    onClick={() => handleBrowseDir(path)}
                    className="hover:text-emerald-300"
                  >
                    {seg}
                  </button>
                </span>
              );
            })}
          </div>

          {/* Searchbar */}
          <div className="relative flex items-center">
            <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-2.5 pointer-events-none" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={
                currentArtifact
                  ? `Search versions of ${currentArtifact.group}:${currentArtifact.artifact}...`
                  : 'Filter folders and files...'
              }
              className="w-full pl-8 pr-20 py-1.5 text-xs font-mono bg-zinc-950 border border-zinc-800 text-zinc-100 placeholder:text-zinc-500 focus:outline-none focus:border-emerald-500"
            />
            <div className="absolute right-2 flex items-center gap-1.5">
              {totalEntries > 0 && (
                <span className="text-[11px] font-mono text-zinc-500">
                  {searchQuery.trim()
                    ? `${visibleEntries.length}/${totalEntries}`
                    : `${totalEntries}`}
                </span>
              )}
              {searchQuery && (
                <button
                  type="button"
                  onClick={() => setSearchQuery('')}
                  className="p-0.5 text-zinc-500 hover:text-zinc-200"
                  title="Clear search"
                >
                  <X className="w-3 h-3" />
                </button>
              )}
            </div>
          </div>
        </div>

        {/* Directory listing */}
        <div className="flex-1 overflow-y-auto divide-y divide-zinc-900">
          {browseQuery.isLoading && (
            <div className="p-4 text-xs text-zinc-500">Browsing {selectedRepo}...</div>
          )}
          {browseQuery.error && (
            <div className="p-4 text-xs text-amber-400">
              Live tree browse unavailable for this repository/path ({(browseQuery.error as Error).message}). You can still use the manual GAV loader below.
            </div>
          )}
          {!browseQuery.isLoading && !browseQuery.error && visibleEntries.length === 0 && (
            <div className="p-4 text-xs text-zinc-500">
              {searchQuery.trim()
                ? `No entries matching "${searchQuery.trim()}".`
                : 'This directory is empty.'}
            </div>
          )}
          {visibleEntries.map((entry) => {
            const isVersionDir = Boolean(currentArtifact && entry.entry_type === 'directory');
            const gavKey = currentArtifact
              ? `${currentArtifact.group}:${currentArtifact.artifact}:${entry.name}`
              : null;
            const liveJob = gavKey ? activeJobByKey.get(gavKey) : undefined;
            const indexedSrc = gavKey ? indexedSourceByKey.get(gavKey) : undefined;
            const isLatest =
              isVersionDir &&
              versionsQuery.data?.latest !== null &&
              versionsQuery.data?.latest === entry.name;

            return (
              <div
                key={entry.path}
                className="px-4 py-2 flex items-center justify-between gap-3 text-xs hover:bg-zinc-900/50"
              >
                {entry.entry_type === 'directory' ? (
                  <button
                    type="button"
                    onClick={() => handleBrowseDir(entry.path)}
                    className="flex items-center gap-2 font-mono text-zinc-200 hover:text-emerald-300 text-left min-w-0 truncate"
                  >
                    <Folder className="w-3.5 h-3.5 text-sky-400 shrink-0" />
                    <span className="truncate">{entry.name}/</span>
                    {isLatest && (
                      <span className="px-1.5 py-0.2 text-[10px] bg-emerald-500/15 border border-emerald-500/30 text-emerald-300 shrink-0">
                        latest
                      </span>
                    )}
                  </button>
                ) : (
                  <div className="flex items-center gap-2 font-mono text-zinc-400 min-w-0 truncate">
                    <FileArchive className="w-3.5 h-3.5 text-zinc-500 shrink-0" />
                    <span className="truncate">{entry.name}</span>
                  </div>
                )}

                <div className="flex items-center gap-2 shrink-0">
                  {isVersionDir && currentArtifact && (
                    <>
                      {liveJob ? (
                        <div className="inline-flex items-center gap-1.5">
                          <span className="font-mono text-[11px] text-amber-300">
                            {liveJob.progress_pct}%
                          </span>
                          <button
                            type="button"
                            disabled={cancelJobMutation.isPending}
                            onClick={() => cancelJobMutation.mutate(liveJob.id)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-rose-500/40 bg-rose-500/15 text-rose-300 hover:bg-rose-500/25 disabled:opacity-40"
                            title="Stop indexing job"
                          >
                            <Square className="w-2.5 h-2.5 fill-current" /> Stop
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          disabled={loadMutation.isPending}
                          onClick={() =>
                            loadMutation.mutate({
                              repository_name: selectedRepo,
                              group_id: currentArtifact.group,
                              artifact_id: currentArtifact.artifact,
                              version: entry.name,
                              profile_slugs: selectedProfileSlug ? [selectedProfileSlug] : [],
                            })
                          }
                          className={
                            indexedSrc && indexedSrc.status === 'ready'
                              ? 'inline-flex items-center gap-1 px-2 py-0.5 text-[11px] font-mono bg-emerald-950/40 border border-emerald-500/40 text-emerald-300 hover:border-emerald-400 disabled:opacity-40'
                              : 'inline-flex items-center gap-1 px-2 py-0.5 text-[11px] font-mono bg-zinc-950 border border-zinc-700 text-zinc-200 hover:border-emerald-500 hover:text-emerald-300 disabled:opacity-40'
                          }
                          title={
                            indexedSrc && indexedSrc.status === 'ready'
                              ? `Already indexed (${indexedSrc.symbol_count.toLocaleString()} symbols) — click to attach or refresh`
                              : `Download & index ${currentArtifact.group}:${currentArtifact.artifact}:${entry.name}`
                          }
                        >
                          {indexedSrc && indexedSrc.status === 'ready' ? (
                            <>
                              <Check className="w-2.5 h-2.5" /> Indexed
                            </>
                          ) : (
                            <>
                              <Download className="w-2.5 h-2.5" /> Download
                            </>
                          )}
                        </button>
                      )}
                    </>
                  )}

                  {entry.content_length != null && (
                    <span className="font-mono text-[11px] text-zinc-600">
                      {(entry.content_length / 1024).toFixed(1)} KB
                    </span>
                  )}
                </div>
              </div>
            );
          })}
        </div>

        {/* Manual GAV Loader */}
        <form
          onSubmit={handleManualSubmit}
          className="p-3 border-t border-zinc-800 bg-zinc-900/40 flex items-center gap-2"
        >
          <select
            value={manualRepo}
            onChange={(e) => setManualRepo(e.target.value)}
            className="px-2 py-1.5 text-xs font-mono bg-zinc-950 border border-zinc-800 text-zinc-200"
          >
            {repos.map((r) => (
              <option key={r.id} value={r.name}>
                {r.name}
              </option>
            ))}
          </select>
          <input
            value={manualGav}
            onChange={(e) => setManualGav(e.target.value)}
            placeholder="group:artifact[:version]  e.g. com.daqem.arc:arc-common:19.0.1"
            className="flex-1 px-2.5 py-1.5 text-xs font-mono bg-zinc-950 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
          />
          <button
            type="submit"
            disabled={loadMutation.isPending}
            className="px-3 py-1.5 text-xs bg-emerald-600 text-zinc-950 font-medium hover:bg-emerald-500 disabled:opacity-50"
          >
            Load
          </button>
        </form>
      </section>

      {/* Right: Loaded Maven Artifacts */}
      <section className="flex flex-col min-h-0 overflow-hidden">
        <div className="px-4 py-3 border-b border-zinc-800 flex items-center justify-between">
          <div>
            <h2 className="text-sm font-semibold text-zinc-100">
              Indexed Maven Artifacts ({mavenSources.length})
            </h2>
            <p className="text-[11px] text-zinc-500">
              {selectedProfileSlug
                ? `Newly loaded artifacts auto-attach to profile "${selectedProfileSlug}"`
                : 'Select a profile in the top bar to auto-attach newly loaded artifacts'}
            </p>
          </div>
        </div>

        {updateMsg && (
          <div className="px-4 py-2 text-xs bg-zinc-900 border-b border-zinc-800 text-emerald-300 flex items-center justify-between">
            <span className="font-mono">{updateMsg}</span>
            <button
              type="button"
              onClick={() => setUpdateMsg(null)}
              className="text-zinc-500 hover:text-zinc-200"
            >
              dismiss
            </button>
          </div>
        )}

        <div className="flex-1 overflow-y-auto">
          <table className="w-full text-xs">
            <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800 sticky top-0">
              <tr>
                <th className="py-2 px-3 font-medium">Artifact</th>
                <th className="py-2 px-3 font-medium">Version</th>
                <th className="py-2 px-3 font-medium">Status</th>
                <th className="py-2 px-3 font-medium text-right">Symbols</th>
                <th className="py-2 px-3 font-medium text-right">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70">
              {mavenSources.map((src) => {
                const liveJob =
                  activeJobByKey.get(`${src.origin}:${src.version}`) ??
                  activeJobByKey.get(`${src.origin}:latest`);
                return (
                <tr key={src.id} className="hover:bg-zinc-900/40">
                  <td className="py-2 px-3 font-mono text-zinc-200">{src.origin}</td>
                  <td className="py-2 px-3 font-mono text-zinc-300">{src.version}</td>
                  <td className="py-2 px-3">
                    <div className="flex items-center gap-1.5">
                      <StatusBadge status={liveJob ? 'indexing' : src.status} />
                      {liveJob && (
                        <span className="font-mono text-[11px] text-amber-300">
                          {liveJob.progress_pct}%
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="py-2 px-3 font-mono text-right text-zinc-300">
                    {src.symbol_count.toLocaleString()}
                  </td>
                  <td className="py-2 px-3 text-right">
                    <div className="inline-flex items-center gap-1.5">
                      {liveJob ? (
                        <button
                          type="button"
                          disabled={cancelJobMutation.isPending}
                          onClick={() => cancelJobMutation.mutate(liveJob.id)}
                          className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-rose-500/40 bg-rose-500/15 text-rose-300 hover:bg-rose-500/25 disabled:opacity-40"
                          title="Stop / kill indexing job"
                        >
                          <Square className="w-2.5 h-2.5 fill-current" /> Stop
                        </button>
                      ) : (
                        <>
                          <button
                            type="button"
                            disabled={loadMutation.isPending}
                            onClick={() => reindexSource(src)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
                            title="Re-index artifact"
                          >
                            <RotateCcw className="w-2.5 h-2.5" /> Re-index
                          </button>
                          <button
                            type="button"
                            onClick={() => void checkUpdatesForSource(src)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
                          >
                            <RefreshCw className="w-2.5 h-2.5" /> Check Updates
                          </button>
                        </>
                      )}
                      <button
                        type="button"
                        onClick={() => deleteSourceMutation.mutate(src.id)}
                        className="p-1 text-rose-400 hover:bg-rose-950/40"
                        title="Delete source"
                      >
                        <Trash2 className="w-3 h-3" />
                      </button>
                    </div>
                  </td>
                </tr>
                );
              })}
              {mavenSources.length === 0 && (
                <tr>
                  <td colSpan={5} className="py-8 text-center text-zinc-500">
                    No Maven artifacts indexed yet. Browse <span className="font-mono">daqem-releases</span> on the left to load one.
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
