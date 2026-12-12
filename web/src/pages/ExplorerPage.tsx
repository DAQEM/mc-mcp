import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import * as Tabs from '@radix-ui/react-tabs';
import { Search, Code2, Cpu } from 'lucide-react';
import { api, type SymbolSearchHit } from '../api/client';
import { JavaCodeView } from '../components/JavaCodeView';
import { TierBadge } from './ProfilesPage';

interface ExplorerPageProps {
  profileSlug: string | null;
}

export function ExplorerPage({ profileSlug }: ExplorerPageProps) {
  const [query, setQuery] = useState('');
  const [tier, setTier] = useState('');
  const [kind, setKind] = useState('');
  const [selectedHit, setSelectedHit] = useState<SymbolSearchHit | null>(null);
  const [includeInherited, setIncludeInherited] = useState(false);

  const searchQuery = useQuery({
    queryKey: ['explorer-search', profileSlug, query, tier, kind],
    queryFn: () =>
      api.searchSymbols(profileSlug!, query.trim(), tier || undefined, kind || undefined),
    enabled: Boolean(profileSlug && query.trim().length >= 2),
  });

  const sourceQuery = useQuery({
    queryKey: ['explorer-source', profileSlug, selectedHit?.fqcn],
    queryFn: () => api.getSource(profileSlug!, selectedHit!.fqcn),
    enabled: Boolean(profileSlug && selectedHit),
    retry: false,
  });

  const bytecodeQuery = useQuery({
    queryKey: ['explorer-bytecode', profileSlug, selectedHit?.fqcn, includeInherited],
    queryFn: () => api.getBytecode(profileSlug!, selectedHit!.fqcn, includeInherited),
    enabled: Boolean(profileSlug && selectedHit),
    retry: false,
  });

  if (!profileSlug) {
    return (
      <div className="p-8 text-center text-xs text-zinc-500">
        Select or create a Profile to search symbols.
      </div>
    );
  }

  const hits = searchQuery.data?.results ?? [];

  return (
    <div className="grid grid-cols-1 lg:grid-cols-12 h-[calc(100vh-3rem)] divide-y lg:divide-y-0 lg:divide-x divide-zinc-800">
      {/* Left: Search & Hit List */}
      <section className="lg:col-span-5 flex flex-col min-h-0 overflow-hidden">
        <div className="p-3 border-b border-zinc-800 space-y-2">
          <div className="relative">
            <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-2.5 top-2.5" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search FQCN, class, method, field (e.g. Level, Player, tick)..."
              className="w-full pl-8 pr-3 py-1.5 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
            />
          </div>
          <div className="flex items-center gap-2 text-xs">
            <select
              value={tier}
              onChange={(e) => setTier(e.target.value)}
              className="px-2 py-1 bg-zinc-900 border border-zinc-800 text-zinc-300"
            >
              <option value="">All Tiers</option>
              <option value="workspace">Workspace</option>
              <option value="maven">Maven</option>
              <option value="vanilla">Vanilla</option>
            </select>
            <select
              value={kind}
              onChange={(e) => setKind(e.target.value)}
              className="px-2 py-1 bg-zinc-900 border border-zinc-800 text-zinc-300"
            >
              <option value="">All Kinds</option>
              <option value="class">class</option>
              <option value="interface">interface</option>
              <option value="record">record</option>
              <option value="enum">enum</option>
              <option value="method">method</option>
              <option value="constructor">constructor</option>
              <option value="field">field</option>
            </select>
            <span className="ml-auto font-mono text-[11px] text-zinc-500">
              {hits.length} results
            </span>
          </div>
        </div>

        <div className="flex-1 overflow-y-auto divide-y divide-zinc-900">
          {hits.map((hit) => {
            const active = selectedHit?.id === hit.id;
            return (
              <button
                key={hit.id}
                type="button"
                onClick={() => setSelectedHit(hit)}
                className={`w-full text-left px-3 py-2 text-xs transition-colors ${
                  active
                    ? 'bg-zinc-900 border-l-2 border-emerald-400'
                    : 'hover:bg-zinc-900/50 border-l-2 border-transparent'
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-mono font-medium text-zinc-100 truncate">
                    {hit.member_name ? `${hit.simple_name}.${hit.member_name}` : hit.simple_name}
                  </span>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <span className="font-mono text-[10px] text-zinc-500">{hit.kind}</span>
                    <TierBadge tier={hit.source_tier} />
                  </div>
                </div>
                <div className="mt-0.5 font-mono text-[11px] text-zinc-400 truncate">
                  {hit.fqcn}
                </div>
                <div className="mt-0.5 font-mono text-[11px] text-zinc-500 truncate">
                  {hit.jvm_descriptor ?? hit.signature}
                </div>
              </button>
            );
          })}
          {query.trim().length < 2 && (
            <div className="p-6 text-center text-xs text-zinc-500">
              Type at least 2 characters to fuzzy-search indexed Java 25 symbols in{' '}
              <span className="font-mono text-zinc-300">{profileSlug}</span>.
            </div>
          )}
          {query.trim().length >= 2 && !searchQuery.isLoading && hits.length === 0 && (
            <div className="p-6 text-center text-xs text-zinc-500">
              No symbols matched <span className="font-mono">{query}</span>.
            </div>
          )}
        </div>
      </section>

      {/* Right: Source Viewer + Bytecode Inspector Tabs */}
      <section className="lg:col-span-7 flex flex-col min-h-0 overflow-hidden">
        {selectedHit ? (
          <Tabs.Root defaultValue="source" className="flex-1 flex flex-col min-h-0">
            <div className="px-4 py-2 border-b border-zinc-800 flex items-center justify-between gap-3 bg-zinc-900/40">
              <div className="min-w-0">
                <div className="font-mono text-xs text-zinc-100 truncate">{selectedHit.fqcn}</div>
                <div className="font-mono text-[11px] text-zinc-500 truncate">
                  {selectedHit.source_tag} · {selectedHit.file_path}
                  {selectedHit.line_start ? `:${selectedHit.line_start}` : ''}
                </div>
              </div>
              <Tabs.List className="flex border border-zinc-800 text-xs shrink-0">
                <Tabs.Trigger
                  value="source"
                  className="inline-flex items-center gap-1.5 px-3 py-1 text-zinc-400 data-[state=active]:bg-zinc-800 data-[state=active]:text-emerald-300"
                >
                  <Code2 className="w-3.5 h-3.5" /> Source
                </Tabs.Trigger>
                <Tabs.Trigger
                  value="bytecode"
                  className="inline-flex items-center gap-1.5 px-3 py-1 text-zinc-400 data-[state=active]:bg-zinc-800 data-[state=active]:text-emerald-300"
                >
                  <Cpu className="w-3.5 h-3.5" /> Bytecode
                </Tabs.Trigger>
              </Tabs.List>
            </div>

            <Tabs.Content value="source" className="flex-1 overflow-auto min-h-0">
              {sourceQuery.isLoading && (
                <div className="p-4 text-xs text-zinc-500">Loading Java source...</div>
              )}
              {sourceQuery.error && (
                <div className="p-4 text-xs text-amber-400">
                  {(sourceQuery.error as Error).message}
                </div>
              )}
              {sourceQuery.data && (
                <JavaCodeView
                  code={sourceQuery.data.content}
                  startLine={sourceQuery.data.start_line}
                  highlightLine={selectedHit.line_start}
                />
              )}
            </Tabs.Content>

            <Tabs.Content value="bytecode" className="flex-1 overflow-auto min-h-0 p-4 space-y-4">
              <div className="flex items-center justify-between">
                <label className="flex items-center gap-2 text-xs text-zinc-300">
                  <input
                    type="checkbox"
                    checked={includeInherited}
                    onChange={(e) => setIncludeInherited(e.target.checked)}
                  />
                  Include inherited members
                </label>
                {bytecodeQuery.data && (
                  <span className="font-mono text-xs text-zinc-400">
                    {bytecodeQuery.data.java_version_label} (v{bytecodeQuery.data.major_version}.
                    {bytecodeQuery.data.minor_version}) · flags 0x
                    {bytecodeQuery.data.access_flags.toString(16)}
                  </span>
                )}
              </div>

              {bytecodeQuery.data && (
                <>
                  <div className="text-xs font-mono space-y-1 border border-zinc-800 p-3 bg-zinc-900/40">
                    <div>
                      <span className="text-zinc-500">internal: </span>
                      <span className="text-zinc-200">{bytecodeQuery.data.internal_name}</span>
                    </div>
                    <div>
                      <span className="text-zinc-500">modifiers: </span>
                      <span className="text-emerald-300">
                        {bytecodeQuery.data.modifiers.join(' ')}
                      </span>
                    </div>
                    {bytecodeQuery.data.super_fqcn && (
                      <div>
                        <span className="text-zinc-500">extends: </span>
                        <span className="text-sky-300">{bytecodeQuery.data.super_fqcn}</span>
                      </div>
                    )}
                    {bytecodeQuery.data.interfaces.length > 0 && (
                      <div>
                        <span className="text-zinc-500">implements: </span>
                        <span className="text-violet-300">
                          {bytecodeQuery.data.interfaces.join(', ')}
                        </span>
                      </div>
                    )}
                  </div>

                  {bytecodeQuery.data.record_components.length > 0 && (
                    <div>
                      <h3 className="text-xs font-semibold uppercase tracking-wider text-zinc-400 mb-1.5">
                        Record Components ({bytecodeQuery.data.record_components.length})
                      </h3>
                      <table className="w-full text-xs border border-zinc-800 font-mono">
                        <tbody className="divide-y divide-zinc-800/70">
                          {bytecodeQuery.data.record_components.map((rc) => (
                            <tr key={rc.name}>
                              <td className="py-1.5 px-2.5 text-zinc-200">{rc.name}</td>
                              <td className="py-1.5 px-2.5 text-emerald-300">{rc.descriptor}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}

                  <div>
                    <h3 className="text-xs font-semibold uppercase tracking-wider text-zinc-400 mb-1.5">
                      Fields ({bytecodeQuery.data.fields.length})
                    </h3>
                    <table className="w-full text-xs border border-zinc-800 font-mono">
                      <thead className="bg-zinc-900 text-zinc-500 text-left">
                        <tr>
                          <th className="py-1.5 px-2.5">Name</th>
                          <th className="py-1.5 px-2.5">JVM Descriptor</th>
                          <th className="py-1.5 px-2.5">Modifiers</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-zinc-800/70">
                        {bytecodeQuery.data.fields.map((f, idx) => (
                          <tr key={`${f.declared_in}-${f.name}-${idx}`}>
                            <td className="py-1.5 px-2.5 text-zinc-200">{f.name}</td>
                            <td className="py-1.5 px-2.5 text-amber-300">{f.descriptor}</td>
                            <td className="py-1.5 px-2.5 text-zinc-500">
                              {f.modifiers.join(' ')}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>

                  <div>
                    <h3 className="text-xs font-semibold uppercase tracking-wider text-zinc-400 mb-1.5">
                      Methods & Constructors ({bytecodeQuery.data.methods.length})
                    </h3>
                    <table className="w-full text-xs border border-zinc-800 font-mono">
                      <thead className="bg-zinc-900 text-zinc-500 text-left">
                        <tr>
                          <th className="py-1.5 px-2.5">Name</th>
                          <th className="py-1.5 px-2.5">JVM Descriptor</th>
                          <th className="py-1.5 px-2.5">Modifiers</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-zinc-800/70">
                        {bytecodeQuery.data.methods.map((m, idx) => (
                          <tr key={`${m.declared_in}-${m.name}-${m.descriptor}-${idx}`}>
                            <td className="py-1.5 px-2.5 text-zinc-200">{m.name}</td>
                            <td className="py-1.5 px-2.5 text-emerald-300 break-all">
                              {m.descriptor}
                            </td>
                            <td className="py-1.5 px-2.5 text-zinc-500">
                              {m.modifiers.join(' ')}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </>
              )}
            </Tabs.Content>
          </Tabs.Root>
        ) : (
          <div className="flex-1 flex items-center justify-center text-xs text-zinc-500">
            Select a symbol on the left to inspect Java source and Java 25 bytecode descriptors.
          </div>
        )}
      </section>
    </div>
  );
}
