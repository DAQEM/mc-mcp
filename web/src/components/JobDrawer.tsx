import { ChevronDown, ChevronUp, Loader2, CheckCircle2, XCircle, Clock } from 'lucide-react';
import type { JobRecord } from '../api/client';

interface JobDrawerProps {
  jobs: JobRecord[];
  open: boolean;
  onToggle: () => void;
}

export function JobDrawer({ jobs, open, onToggle }: JobDrawerProps) {
  const activeJobs = jobs.filter((j) => j.status === 'queued' || j.status === 'running');
  if (activeJobs.length === 0 && !open) {
    return null;
  }

  return (
    <div className="fixed bottom-0 right-4 z-40 w-[440px] max-w-[calc(100vw-2rem)] border border-b-0 border-zinc-800 bg-zinc-950 shadow-2xl">
      <button
        type="button"
        onClick={onToggle}
        className="w-full flex items-center justify-between px-3 py-2 text-xs font-medium bg-zinc-900 border-b border-zinc-800 hover:bg-zinc-800/80 transition-colors"
      >
        <div className="flex items-center gap-2">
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
        </div>
        {open ? (
          <ChevronDown className="w-3.5 h-3.5 text-zinc-400" />
        ) : (
          <ChevronUp className="w-3.5 h-3.5 text-zinc-400" />
        )}
      </button>

      {(open || activeJobs.length > 0) && (
        <div className="max-h-64 overflow-y-auto divide-y divide-zinc-800/80">
          {(open ? jobs.slice(0, 12) : activeJobs).map((job) => (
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
                  <span className="font-mono text-zinc-200 truncate">{job.target_label}</span>
                </div>
                <span className="font-mono text-[11px] text-zinc-400 shrink-0">
                  {job.progress_pct}%
                </span>
              </div>
              <div className="mt-1 h-1 w-full bg-zinc-900 overflow-hidden">
                <div
                  className={
                    job.status === 'failed'
                      ? 'h-full bg-rose-500 transition-all'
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
          ))}
        </div>
      )}
    </div>
  );
}
