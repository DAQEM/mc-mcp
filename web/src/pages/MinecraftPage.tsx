import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Download, RefreshCw, Trash2, Square, RotateCcw } from 'lucide-react';
import { api, type JobRecord } from '../api/client';
import { StatusBadge } from './ProfilesPage';

interface MinecraftPageProps {
  jobs: JobRecord[];
  localWorkersEnabled?: boolean;
}

export function MinecraftPage({ jobs, localWorkersEnabled = true }: MinecraftPageProps) {
  const qc = useQueryClient();
  const [includeSnapshots, setIncludeSnapshots] = useState(false);

  const manifestQuery = useQuery({
    queryKey: ['mc-manifest', includeSnapshots],
    queryFn: () => api.getMinecraftManifest(includeSnapshots),
  });

  const indexMutation = useMutation({
    mutationFn: ({ version, force }: { version: string; force: boolean }) =>
      api.indexMinecraft(version, force),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
      qc.invalidateQueries({ queryKey: ['sources'] });
    },
  });

  const cancelMutation = useMutation({
    mutationFn: (jobId: string) => api.cancelJob(jobId),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
      qc.invalidateQueries({ queryKey: ['sources'] });
    },
  });

  const retryMutation = useMutation({
    mutationFn: (jobId: string) => api.retryJob(jobId, true),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
      qc.invalidateQueries({ queryKey: ['sources'] });
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (version: string) => api.deleteMinecraft(version),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['mc-manifest'] });
      qc.invalidateQueries({ queryKey: ['sources'] });
      qc.invalidateQueries({ queryKey: ['profiles'] });
    },
  });

  const activeByVersion = new Map<string, JobRecord>();
  for (const job of jobs) {
    if (
      job.job_type === 'index_minecraft' &&
      (job.status === 'queued' || job.status === 'running')
    ) {
      const ver = job.target_label.replace(/^minecraft:/, '');
      activeByVersion.set(ver, job);
    }
  }

  const versions = manifestQuery.data?.versions ?? [];

  return (
    <div className="p-5 max-w-6xl mx-auto space-y-4">
      <div className="flex items-center justify-between border-b border-zinc-800 pb-3">
        <div>
          <h1 className="text-base font-semibold text-zinc-100">
            Minecraft 26.x Unobfuscated Versions
          </h1>
          <p className="text-xs text-zinc-500 mt-0.5">
            Fetches official Mojang client.jar, indexes Java 25 bytecode via ristretto_classfile, and decompiles with Vineflower 1.12.0.
          </p>
        </div>
        <label className="flex items-center gap-2 text-xs text-zinc-300 select-none">
          <input
            type="checkbox"
            checked={includeSnapshots}
            onChange={(e) => setIncludeSnapshots(e.target.checked)}
          />
          Include snapshots / pre-releases
        </label>
      </div>

      {!localWorkersEnabled && (
        <div className="px-3 py-2.5 border border-sky-500/30 bg-sky-950/20 text-xs text-sky-200 flex flex-wrap items-center justify-between gap-2">
          <span>
            Remote worker mode (<code className="font-mono text-sky-300">LOCAL_WORKERS=false</code>): queued jobs wait for your PC worker.
          </span>
          <code className="font-mono text-[11px] px-2 py-0.5 bg-zinc-950 border border-zinc-800 text-zinc-200">
            mc-mcp worker --server {window.location.origin} --token &lt;api-token&gt;
          </code>
        </div>
      )}

      <div className="border border-zinc-800 overflow-x-auto">
        <table className="w-full text-xs">
          <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
            <tr>
              <th className="py-2 px-3 font-medium">Version</th>
              <th className="py-2 px-3 font-medium">Type</th>
              <th className="py-2 px-3 font-medium">Released</th>
              <th className="py-2 px-3 font-medium">Status</th>
              <th className="py-2 px-3 font-medium text-right">Symbols</th>
              <th className="py-2 px-3 font-medium text-right">Actions</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-zinc-800/70">
            {versions.map((v) => {
              const liveJob = activeByVersion.get(v.id);
              const displayStatus = liveJob
                ? `indexing ${liveJob.progress_pct}%`
                : v.status;
              return (
                <tr key={v.id} className="hover:bg-zinc-900/40">
                  <td className="py-2 px-3 font-mono font-medium text-zinc-100">{v.id}</td>
                  <td className="py-2 px-3 font-mono text-zinc-400">{v.version_type}</td>
                  <td className="py-2 px-3 font-mono text-zinc-500">
                    {v.release_time.slice(0, 10)}
                  </td>
                  <td className="py-2 px-3">
                    <div className="flex items-center gap-2">
                      <StatusBadge status={liveJob ? 'indexing' : v.status} />
                      {liveJob && (
                        <span className="font-mono text-[11px] text-amber-300">
                          {displayStatus}
                        </span>
                      )}
                      {v.error_message && (
                        <span
                          className="text-[11px] text-rose-400 truncate max-w-xs"
                          title={v.error_message}
                        >
                          {v.error_message}
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="py-2 px-3 font-mono text-right text-zinc-300">
                    {v.symbol_count > 0 ? v.symbol_count.toLocaleString() : '—'}
                  </td>
                  <td className="py-2 px-3 text-right">
                    <div className="inline-flex items-center gap-1.5">
                      {liveJob ? (
                        <>
                          <button
                            type="button"
                            disabled={cancelMutation.isPending}
                            onClick={() => cancelMutation.mutate(liveJob.id)}
                            className="inline-flex items-center gap-1 px-2 py-1 text-xs bg-rose-500/15 border border-rose-500/40 text-rose-300 hover:bg-rose-500/25 disabled:opacity-40"
                            title="Stop / kill indexing job"
                          >
                            <Square className="w-2.5 h-2.5 fill-current" /> Stop
                          </button>
                          <button
                            type="button"
                            disabled={retryMutation.isPending}
                            onClick={() => retryMutation.mutate(liveJob.id)}
                            className="inline-flex items-center gap-1 px-2 py-1 text-xs bg-zinc-900 border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
                            title="Kill and restart indexing from scratch"
                          >
                            <RotateCcw className="w-3 h-3" /> Restart
                          </button>
                        </>
                      ) : !v.indexed ? (
                        <button
                          type="button"
                          disabled={indexMutation.isPending}
                          onClick={() =>
                            indexMutation.mutate({ version: v.id, force: v.status === 'failed' })
                          }
                          className="inline-flex items-center gap-1 px-2 py-1 text-xs bg-emerald-500/15 border border-emerald-500/30 text-emerald-300 hover:bg-emerald-500/25 disabled:opacity-40"
                        >
                          {v.status === 'failed' ? (
                            <>
                              <RotateCcw className="w-3 h-3" /> Retry
                            </>
                          ) : (
                            <>
                              <Download className="w-3 h-3" /> Load
                            </>
                          )}
                        </button>
                      ) : (
                        <>
                          <button
                            type="button"
                            disabled={indexMutation.isPending}
                            onClick={() => indexMutation.mutate({ version: v.id, force: true })}
                            className="inline-flex items-center gap-1 px-2 py-1 text-xs bg-zinc-900 border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
                          >
                            <RefreshCw className="w-3 h-3" /> Re-index
                          </button>
                          <button
                            type="button"
                            onClick={() => deleteMutation.mutate(v.id)}
                            className="inline-flex items-center gap-1 px-2 py-1 text-xs border border-zinc-800 text-rose-400 hover:bg-rose-950/40"
                            title="Delete cached version"
                          >
                            <Trash2 className="w-3 h-3" />
                          </button>
                        </>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
            {versions.length === 0 && (
              <tr>
                <td colSpan={6} className="py-8 text-center text-zinc-500">
                  {manifestQuery.isLoading
                    ? 'Fetching Mojang manifest v2...'
                    : 'No Minecraft 26.x versions found.'}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
