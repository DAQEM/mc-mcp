import { useMutation, useQueryClient } from '@tanstack/react-query';
import {
  ChevronDown,
  ChevronUp,
  Loader2,
  CheckCircle2,
  XCircle,
  Clock,
  Square,
  RotateCcw,
  Ban,
} from 'lucide-react';
import { api, type JobRecord } from '../api/client';

interface JobDrawerProps {
  jobs: JobRecord[];
  open: boolean;
  onToggle: () => void;
}

export function JobDrawer({ jobs, open, onToggle }: JobDrawerProps) {
  const qc = useQueryClient();

  const cancelMutation = useMutation({
    mutationFn: (id: string) => api.cancelJob(id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['sources'] });
      void qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const cancelAllMutation = useMutation({
    mutationFn: () => api.cancelAllJobs(),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['sources'] });
      void qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const retryMutation = useMutation({
    mutationFn: (id: string) => api.retryJob(id, true),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['sources'] });
      void qc.invalidateQueries({ queryKey: ['mc-manifest'] });
    },
  });

  const activeJobs = jobs.filter((j) => j.status === 'queued' || j.status === 'running');
  if (activeJobs.length === 0 && !open) {
    return null;
  }

  return (
    <div className="fixed bottom-0 right-4 z-40 w-[460px] max-w-[calc(100vw-2rem)] border border-b-0 border-zinc-800 bg-zinc-950 shadow-2xl">
      <div className="w-full flex items-center justify-between px-3 py-2 text-xs font-medium bg-zinc-900 border-b border-zinc-800">
        <button
          type="button"
          onClick={onToggle}
          className="flex items-center gap-2 flex-1 text-left hover:text-zinc-100 transition-colors"
        >
          {activeJobs.length > 0 ? (
            <Loader2 className="w-3.5 h-3.5 text-emerald-400 animate-spin" />
          ) : (
            <CheckCircle2 className="w-3.5 h-3.5 text-zinc-400" />
          )}
          <span className="text-zinc-200">
            {activeJobs.length > 0
              ? `${activeJobs.length} active indexing job${activeJobs.length > 1 ? 's' : ''}`
              : 'Recent Jobs'}
          </span>
        </button>

        <div className="flex items-center gap-2">
          {activeJobs.length > 0 && (
            <button
              type="button"
              disabled={cancelAllMutation.isPending}
              onClick={() => cancelAllMutation.mutate()}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 text-[10px] font-mono border border-rose-500/40 bg-rose-950/30 text-rose-300 hover:bg-rose-950/60 disabled:opacity-50"
              title="Stop and kill all active indexing jobs"
            >
              <Square className="w-2.5 h-2.5 fill-current" />
              Stop All
            </button>
          )}
          <button
            type="button"
            onClick={onToggle}
            className="text-zinc-400 hover:text-zinc-200"
            title={open ? 'Collapse drawer' : 'Expand drawer'}
          >
            {open ? <ChevronDown className="w-3.5 h-3.5" /> : <ChevronUp className="w-3.5 h-3.5" />}
          </button>
        </div>
      </div>

      {(open || activeJobs.length > 0) && (
        <div className="max-h-72 overflow-y-auto divide-y divide-zinc-800/80">
          {(open ? jobs.slice(0, 15) : activeJobs).map((job) => {
            const isActive = job.status === 'queued' || job.status === 'running';
            const canRestart =
              job.job_type === 'index_minecraft' || job.job_type === 'index_maven';
            return (
              <div key={job.id} className="px-3 py-2 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 min-w-0">
                    {job.status === 'running' && (
                      <Loader2 className="w-3 h-3 text-emerald-400 animate-spin shrink-0" />
                    )}
                    {job.status === 'queued' && (
                      <Clock className="w-3 h-3 text-amber-400 shrink-0" />
                    )}
                    {job.status === 'succeeded' && (
                      <CheckCircle2 className="w-3 h-3 text-emerald-500 shrink-0" />
                    )}
                    {job.status === 'failed' && (
                      <XCircle className="w-3 h-3 text-rose-500 shrink-0" />
                    )}
                    {job.status === 'cancelled' && (
                      <Ban className="w-3 h-3 text-zinc-500 shrink-0" />
                    )}
                    <span className="font-mono text-zinc-200 truncate">{job.target_label}</span>
                  </div>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <span className="font-mono text-[11px] text-zinc-400">
                      {job.progress_pct}%
                    </span>
                    {isActive && (
                      <button
                        type="button"
                        disabled={cancelMutation.isPending}
                        onClick={() => cancelMutation.mutate(job.id)}
                        className="p-1 text-rose-400 hover:bg-rose-950/50 border border-rose-500/30 disabled:opacity-40"
                        title="Stop / kill job"
                      >
                        <Square className="w-2.5 h-2.5 fill-current" />
                      </button>
                    )}
                    {canRestart && (
                      <button
                        type="button"
                        disabled={retryMutation.isPending}
                        onClick={() => retryMutation.mutate(job.id)}
                        className="p-1 text-zinc-300 hover:bg-zinc-800 border border-zinc-700 disabled:opacity-40"
                        title={isActive ? 'Kill and restart job' : 'Restart / retry job'}
                      >
                        <RotateCcw className="w-2.5 h-2.5" />
                      </button>
                    )}
                  </div>
                </div>
                <div className="mt-1 h-1 w-full bg-zinc-900 overflow-hidden">
                  <div
                    className={
                      job.status === 'failed'
                        ? 'h-full bg-rose-500 transition-all'
                        : job.status === 'cancelled'
                          ? 'h-full bg-zinc-600 transition-all'
                          : job.status === 'succeeded'
                            ? 'h-full bg-emerald-500 transition-all'
                            : 'h-full bg-emerald-400 transition-all'
                    }
                    style={{ width: `${Math.max(4, job.progress_pct)}%` }}
                  />
                </div>
                <p className="mt-1 text-[11px] text-zinc-400 truncate" title={job.message}>
                  {job.message}
                </p>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
