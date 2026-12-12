import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import * as Tabs from '@radix-ui/react-tabs';
import * as Dialog from '@radix-ui/react-dialog';
import { AlertTriangle, CheckCircle2, XCircle, RefreshCw, X } from 'lucide-react';
import { api, type HookDiagnostic } from '../api/client';
import { JavaCodeView } from '../components/JavaCodeView';

interface ValidatorPageProps {
  profileSlug: string | null;
}

export function ValidatorPage({ profileSlug }: ValidatorPageProps) {
  const [loaderFilter, setLoaderFilter] = useState('');
  const [severityFilter, setSeverityFilter] = useState('');
  const [inspectDiag, setInspectDiag] = useState<HookDiagnostic | null>(null);

  const validateQuery = useQuery({
    queryKey: ['validate-hooks', profileSlug, loaderFilter],
    queryFn: () => api.validateHooks(profileSlug!, loaderFilter || undefined),
    enabled: Boolean(profileSlug),
  });

  const knotQuery = useQuery({
    queryKey: ['resolve-knot', profileSlug, loaderFilter],
    queryFn: () => api.resolveKnot(profileSlug!, loaderFilter || undefined),
    enabled: Boolean(profileSlug),
  });

  const targetSourceQuery = useQuery({
    queryKey: ['validator-source', profileSlug, inspectDiag?.target_fqcn],
    queryFn: () => api.getSource(profileSlug!, inspectDiag!.target_fqcn),
    enabled: Boolean(profileSlug && inspectDiag),
    retry: false,
  });

  if (!profileSlug) {
    return (
      <div className="p-8 text-center text-xs text-zinc-500">
        Select a Profile to run Hook & Knot validation.
      </div>
    );
  }

  const report = validateQuery.data;
  const knot = knotQuery.data;
  const diags = (report?.diagnostics ?? []).filter(
    (d) => !severityFilter || d.severity === severityFilter,
  );

  return (
    <div className="p-5 max-w-6xl mx-auto space-y-4">
      <div className="flex items-center justify-between border-b border-zinc-800 pb-3">
        <div>
          <h1 className="text-base font-semibold text-zinc-100">
            Hook & Knot Validator — <span className="font-mono">{profileSlug}</span>
          </h1>
          <p className="text-xs text-zinc-500 mt-0.5">
            Bytecode-backed validation of Mixins, Fabric Access Wideners, NeoForge Access Transformers, and Knot ServiceLoader parity.
          </p>
        </div>

        <div className="flex items-center gap-2 text-xs">
          <select
            value={loaderFilter}
            onChange={(e) => setLoaderFilter(e.target.value)}
            className="px-2 py-1 bg-zinc-900 border border-zinc-800 text-zinc-300"
          >
            <option value="">All Loaders</option>
            <option value="common">common</option>
            <option value="fabric">fabric</option>
            <option value="neoforge">neoforge</option>
          </select>
          <select
            value={severityFilter}
            onChange={(e) => setSeverityFilter(e.target.value)}
            className="px-2 py-1 bg-zinc-900 border border-zinc-800 text-zinc-300"
          >
            <option value="">All Severities</option>
            <option value="error">Errors only</option>
            <option value="warning">Warnings only</option>
          </select>
          <button
            type="button"
            onClick={() => {
              void validateQuery.refetch();
              void knotQuery.refetch();
            }}
            className="inline-flex items-center gap-1 px-2.5 py-1 bg-zinc-900 border border-zinc-700 text-zinc-200 hover:bg-zinc-800"
          >
            <RefreshCw className="w-3 h-3" /> Re-validate
          </button>
        </div>
      </div>

      {/* Summary strip */}
      {report && (
        <div className="grid grid-cols-4 border border-zinc-800 divide-x divide-zinc-800 text-xs font-mono">
          <div className="px-3 py-2">
            <div className="text-zinc-500">Total Hooks</div>
            <div className="text-base text-zinc-100">{report.total_hooks}</div>
          </div>
          <div className="px-3 py-2">
            <div className="text-zinc-500">Passed</div>
            <div className="text-base text-emerald-400">{report.passed}</div>
          </div>
          <div className="px-3 py-2">
            <div className="text-zinc-500">Warnings</div>
            <div className="text-base text-amber-400">{report.warnings}</div>
          </div>
          <div className="px-3 py-2">
            <div className="text-zinc-500">Errors</div>
            <div className="text-base text-rose-400">{report.errors}</div>
          </div>
        </div>
      )}

      <Tabs.Root defaultValue="hooks" className="space-y-3">
        <Tabs.List className="flex border-b border-zinc-800 text-xs">
          <Tabs.Trigger
            value="hooks"
            className="px-4 py-2 text-zinc-400 border-b-2 border-transparent data-[state=active]:border-emerald-400 data-[state=active]:text-zinc-100"
          >
            Mixins, AW & AT ({diags.length})
          </Tabs.Trigger>
          <Tabs.Trigger
            value="knot"
            className="px-4 py-2 text-zinc-400 border-b-2 border-transparent data-[state=active]:border-emerald-400 data-[state=active]:text-zinc-100"
          >
            Knot ServiceLoader Parity ({knot?.services.length ?? 0})
          </Tabs.Trigger>
        </Tabs.List>

        <Tabs.Content value="hooks">
          <div className="border border-zinc-800 overflow-x-auto">
            <table className="w-full text-xs">
              <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
                <tr>
                  <th className="py-2 px-3 font-medium">Severity</th>
                  <th className="py-2 px-3 font-medium">Kind</th>
                  <th className="py-2 px-3 font-medium">Loader</th>
                  <th className="py-2 px-3 font-medium">File : Line</th>
                  <th className="py-2 px-3 font-medium">Target & Message</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-800/70">
                {diags.map((d, idx) => (
                  <tr
                    key={`${d.file_path}-${d.line}-${idx}`}
                    onClick={() => setInspectDiag(d)}
                    className="hover:bg-zinc-900/60 cursor-pointer"
                  >
                    <td className="py-2 px-3">
                      {d.severity === 'error' ? (
                        <span className="inline-flex items-center gap-1 text-rose-400 font-mono">
                          <XCircle className="w-3.5 h-3.5" /> error
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-amber-400 font-mono">
                          <AlertTriangle className="w-3.5 h-3.5" /> warn
                        </span>
                      )}
                    </td>
                    <td className="py-2 px-3 font-mono text-zinc-300">{d.hook_kind}</td>
                    <td className="py-2 px-3 font-mono text-zinc-400">{d.loader}</td>
                    <td className="py-2 px-3 font-mono text-zinc-300">
                      {d.file_path}:{d.line}
                    </td>
                    <td className="py-2 px-3">
                      <div className="text-zinc-200">{d.message}</div>
                      {d.suggested_matches.length > 0 && (
                        <div className="mt-1 font-mono text-[11px] text-emerald-400">
                          Suggestions: {d.suggested_matches.join(' | ')}
                        </div>
                      )}
                    </td>
                  </tr>
                ))}
                {diags.length === 0 && (
                  <tr>
                    <td colSpan={5} className="py-8 text-center text-zinc-500">
                      {validateQuery.isLoading ? (
                        'Validating hooks...'
                      ) : (
                        <span className="inline-flex items-center gap-1.5 text-emerald-400">
                          <CheckCircle2 className="w-4 h-4" /> Zero hook diagnostics in this profile.
                        </span>
                      )}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </Tabs.Content>

        <Tabs.Content value="knot" className="space-y-4">
          {knot && knot.issues.length > 0 && (
            <div className="border border-rose-500/30 bg-rose-950/20 divide-y divide-rose-500/20 text-xs">
              {knot.issues.map((issue, idx) => (
                <div key={idx} className="px-3 py-2 flex items-center justify-between gap-3">
                  <span className="text-rose-300">{issue.message}</span>
                  <span className="font-mono text-zinc-500">{issue.file_path}</span>
                </div>
              ))}
            </div>
          )}

          <div className="border border-zinc-800 overflow-x-auto">
            <table className="w-full text-xs">
              <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
                <tr>
                  <th className="py-2 px-3 font-medium">Service Interface</th>
                  <th className="py-2 px-3 font-medium">Fabric Bindings</th>
                  <th className="py-2 px-3 font-medium">NeoForge Bindings</th>
                  <th className="py-2 px-3 font-medium">Parity</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-800/70 font-mono">
                {(knot?.services ?? []).map((svc) => (
                  <tr key={svc.service_fqcn} className="hover:bg-zinc-900/40">
                    <td className="py-2 px-3 text-zinc-200">{svc.service_fqcn}</td>
                    <td className="py-2 px-3 text-sky-300">
                      {svc.fabric_impls.map((i) => i.impl_fqcn).join(', ') || '—'}
                    </td>
                    <td className="py-2 px-3 text-violet-300">
                      {svc.neoforge_impls.map((i) => i.impl_fqcn).join(', ') || '—'}
                    </td>
                    <td className="py-2 px-3">
                      {svc.parity_ok ? (
                        <span className="text-emerald-400">OK</span>
                      ) : (
                        <span className="text-rose-400">
                          missing: {svc.missing_loaders.join(', ')}
                        </span>
                      )}
                    </td>
                  </tr>
                ))}
                {(knot?.services.length ?? 0) === 0 && (
                  <tr>
                    <td colSpan={4} className="py-8 text-center font-sans text-zinc-500">
                      No META-INF/services bindings indexed in this profile.
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </Tabs.Content>
      </Tabs.Root>

      {/* Slide-over Target Source Viewer */}
      <Dialog.Root open={Boolean(inspectDiag)} onOpenChange={(o) => !o && setInspectDiag(null)}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 bg-black/70 z-50" />
          <Dialog.Content className="fixed top-0 right-0 bottom-0 z-50 w-full max-w-3xl bg-zinc-950 border-l border-zinc-800 flex flex-col">
            <div className="px-4 py-3 border-b border-zinc-800 flex items-center justify-between">
              <div className="min-w-0">
                <Dialog.Title className="text-xs font-mono text-zinc-100 truncate">
                  Target: {inspectDiag?.target_fqcn}
                </Dialog.Title>
                <p className="text-xs text-rose-400 mt-0.5">{inspectDiag?.message}</p>
              </div>
              <Dialog.Close className="text-zinc-500 hover:text-zinc-200">
                <X className="w-4 h-4" />
              </Dialog.Close>
            </div>
            <div className="flex-1 overflow-auto">
              {targetSourceQuery.data ? (
                <JavaCodeView
                  code={targetSourceQuery.data.content}
                  startLine={targetSourceQuery.data.start_line}
                />
              ) : (
                <div className="p-4 text-xs text-zinc-500">
                  {targetSourceQuery.isLoading
                    ? 'Loading target class source...'
                    : 'Target class source is not indexed in this profile.'}
                </div>
              )}
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}
