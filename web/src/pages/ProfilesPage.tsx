import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import * as Switch from '@radix-ui/react-switch';
import * as Tabs from '@radix-ui/react-tabs';
import { Plus, Trash2, Copy, CopyPlus, Check, Star, Terminal, X } from 'lucide-react';
import { api, type Profile, type SourceRecord } from '../api/client';

interface ProfilesPageProps {
  selectedSlug: string | null;
  onSelectSlug: (slug: string) => void;
}

export function ProfilesPage({ selectedSlug, onSelectSlug }: ProfilesPageProps) {
  const qc = useQueryClient();
  const [createOpen, setCreateOpen] = useState(false);
  const [cloneOpen, setCloneOpen] = useState(false);
  const [configOpen, setConfigOpen] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [slugInput, setSlugInput] = useState('');
  const [nameInput, setNameInput] = useState('');
  const [mcVerInput, setMcVerInput] = useState('26.4');
  const [isDefaultInput, setIsDefaultInput] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const [cloneSlugInput, setCloneSlugInput] = useState('');
  const [cloneNameInput, setCloneNameInput] = useState('');
  const [cloneMcVerInput, setCloneMcVerInput] = useState('');
  const [cloneIsDefaultInput, setCloneIsDefaultInput] = useState(false);
  const [cloneIncludeWorkspace, setCloneIncludeWorkspace] = useState(false);
  const [cloneFormError, setCloneFormError] = useState<string | null>(null);

  const profilesQuery = useQuery({
    queryKey: ['profiles'],
    queryFn: () => api.listProfiles(),
  });
  const sourcesQuery = useQuery({
    queryKey: ['sources'],
    queryFn: () => api.listSources(),
  });

  const profiles = profilesQuery.data?.profiles ?? [];
  const activeProfile: Profile | undefined =
    profiles.find((p) => p.slug === selectedSlug) ?? profiles[0];

  const clientConfigQuery = useQuery({
    queryKey: ['client-config', activeProfile?.slug],
    queryFn: () => api.getClientConfig(activeProfile!.slug),
    enabled: Boolean(activeProfile && configOpen),
  });

  const createMutation = useMutation({
    mutationFn: () =>
      api.createProfile({
        slug: slugInput.trim(),
        display_name: nameInput.trim(),
        mc_version: mcVerInput.trim(),
        is_default: isDefaultInput,
      }),
    onSuccess: (created) => {
      qc.invalidateQueries({ queryKey: ['profiles'] });
      onSelectSlug(created.slug);
      setCreateOpen(false);
      setSlugInput('');
      setNameInput('');
      setFormError(null);
    },
    onError: (err: Error) => setFormError(err.message),
  });

  const cloneMutation = useMutation({
    mutationFn: () => {
      if (!activeProfile) throw new Error('No profile selected');
      return api.cloneProfile(activeProfile.slug, {
        slug: cloneSlugInput.trim(),
        display_name: cloneNameInput.trim(),
        mc_version: cloneMcVerInput.trim() || undefined,
        is_default: cloneIsDefaultInput,
        include_workspace_sources: cloneIncludeWorkspace,
      });
    },
    onSuccess: (created) => {
      qc.invalidateQueries({ queryKey: ['profiles'] });
      onSelectSlug(created.slug);
      setCloneOpen(false);
      setCloneFormError(null);
    },
    onError: (err: Error) => setCloneFormError(err.message),
  });

  const openCloneDialog = () => {
    if (!activeProfile) return;
    setCloneSlugInput(`${activeProfile.slug}-copy`);
    setCloneNameInput(`${activeProfile.display_name} (Copy)`);
    setCloneMcVerInput(activeProfile.mc_version);
    setCloneIsDefaultInput(false);
    setCloneIncludeWorkspace(false);
    setCloneFormError(null);
    setCloneOpen(true);
  };

  const setDefaultMutation = useMutation({
    mutationFn: (slug: string) => api.updateProfile(slug, { is_default: true }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['profiles'] }),
  });

  const deleteMutation = useMutation({
    mutationFn: (slug: string) => api.deleteProfile(slug),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['profiles'] }),
  });

  const updateSourcesMutation = useMutation({
    mutationFn: ({
      slug,
      sources,
    }: {
      slug: string;
      sources: { source_id: number; priority: number }[];
    }) => api.setProfileSources(slug, sources),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['profiles'] }),
  });

  const toggleSourceEnabledMutation = useMutation({
    mutationFn: ({ id, enabled }: { id: number; enabled: boolean }) =>
      api.patchSource(id, enabled),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['profiles'] });
      qc.invalidateQueries({ queryKey: ['sources'] });
    },
  });

  const allSources = sourcesQuery.data?.sources ?? [];
  const attachedIds = new Set(activeProfile?.sources.map((s) => s.source_id) ?? []);

  const toggleAttachSource = (src: SourceRecord, attach: boolean) => {
    if (!activeProfile) return;
    const priority = src.tier === 'workspace' ? 100 : src.tier === 'maven' ? 50 : 10;
    const next = activeProfile.sources
      .filter((s) => s.source_id !== src.id)
      .map((s) => ({ source_id: s.source_id, priority: s.priority }));
    if (attach) {
      next.push({ source_id: src.id, priority });
    }
    updateSourcesMutation.mutate({ slug: activeProfile.slug, sources: next });
  };

  const copyText = (key: string, text: string) => {
    void navigator.clipboard.writeText(text);
    setCopiedKey(key);
    setTimeout(() => setCopiedKey(null), 1500);
  };

  return (
    <div className="flex h-[calc(100vh-3rem)] divide-x divide-zinc-800">
      {/* Sidebar */}
      <aside className="w-64 shrink-0 flex flex-col bg-zinc-950">
        <div className="px-3 py-2.5 border-b border-zinc-800 flex items-center justify-between">
          <span className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            Profiles
          </span>
          <button
            type="button"
            onClick={() => setCreateOpen(true)}
            className="inline-flex items-center gap-1 px-2 py-1 text-xs bg-emerald-500/15 text-emerald-300 border border-emerald-500/30 hover:bg-emerald-500/25"
          >
            <Plus className="w-3 h-3" /> New
          </button>
        </div>

        <div className="flex-1 overflow-y-auto divide-y divide-zinc-900">
          {profiles.map((p) => {
            const selected = activeProfile?.slug === p.slug;
            return (
              <button
                key={p.id}
                type="button"
                onClick={() => onSelectSlug(p.slug)}
                className={`w-full text-left px-3 py-2.5 transition-colors ${
                  selected
                    ? 'bg-zinc-900 border-l-2 border-emerald-400'
                    : 'hover:bg-zinc-900/50 border-l-2 border-transparent'
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-medium text-zinc-100 truncate">
                    {p.display_name}
                  </span>
                  {p.is_default && (
                    <span className="text-[10px] font-mono uppercase px-1.5 py-0.5 bg-emerald-500/15 text-emerald-300 border border-emerald-500/30">
                      default
                    </span>
                  )}
                </div>
                <div className="mt-0.5 flex items-center justify-between text-[11px] font-mono text-zinc-500">
                  <span>{p.slug}</span>
                  <span>MC {p.mc_version}</span>
                </div>
              </button>
            );
          })}
          {profiles.length === 0 && !profilesQuery.isLoading && (
            <div className="p-4 text-xs text-zinc-500">
              No profiles yet. Create a profile (e.g. <span className="font-mono">nomi-26-4</span>) to bind Minecraft, Maven, and Workspace sources.
            </div>
          )}
        </div>
      </aside>

      {/* Main pane */}
      <section className="flex-1 flex flex-col min-w-0 overflow-hidden">
        {activeProfile ? (
          <>
            <header className="px-5 py-3 border-b border-zinc-800 flex items-center justify-between gap-4">
              <div>
                <div className="flex items-center gap-2.5">
                  <h1 className="text-base font-semibold text-zinc-100">
                    {activeProfile.display_name}
                  </h1>
                  <span className="font-mono text-xs text-zinc-400">
                    /{activeProfile.slug}
                  </span>
                  <span className="font-mono text-xs px-1.5 py-0.5 bg-zinc-900 border border-zinc-800 text-zinc-300">
                    MC {activeProfile.mc_version}
                  </span>
                </div>
                <p className="text-xs text-zinc-500 mt-0.5">
                  Resolution priority: Workspace (100) &gt; Maven (50) &gt; Vanilla (10)
                </p>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={openCloneDialog}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs bg-zinc-900 border border-zinc-700 text-zinc-200 hover:bg-zinc-800"
                  title="Clone this profile and its attached sources"
                >
                  <CopyPlus className="w-3.5 h-3.5 text-emerald-400" />
                  Clone
                </button>
                <button
                  type="button"
                  onClick={() => setConfigOpen(true)}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs bg-zinc-900 border border-zinc-700 text-zinc-200 hover:bg-zinc-800"
                >
                  <Terminal className="w-3.5 h-3.5 text-emerald-400" />
                  Client Config
                </button>
                {!activeProfile.is_default && (
                  <button
                    type="button"
                    onClick={() => setDefaultMutation.mutate(activeProfile.slug)}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs bg-zinc-900 border border-zinc-800 text-zinc-300 hover:bg-zinc-800"
                  >
                    <Star className="w-3.5 h-3.5" /> Set Default
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => deleteMutation.mutate(activeProfile.slug)}
                  className="inline-flex items-center gap-1 px-2 py-1.5 text-xs border border-zinc-800 text-rose-400 hover:bg-rose-950/40"
                  title="Delete profile"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              </div>
            </header>

            <div className="flex-1 overflow-y-auto p-5 space-y-6">
              {/* Attached Sources */}
              <div>
                <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400 mb-2">
                  Attached Sources ({activeProfile.sources.length})
                </h2>
                <div className="border border-zinc-800 overflow-x-auto">
                  <table className="w-full text-xs">
                    <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
                      <tr>
                        <th className="py-2 px-3 font-medium">Priority</th>
                        <th className="py-2 px-3 font-medium">Tier</th>
                        <th className="py-2 px-3 font-medium">Origin</th>
                        <th className="py-2 px-3 font-medium">Version</th>
                        <th className="py-2 px-3 font-medium">Status</th>
                        <th className="py-2 px-3 font-medium text-right">Symbols</th>
                        <th className="py-2 px-3 font-medium text-center">Enabled</th>
                        <th className="py-2 px-3 font-medium text-right">Action</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-zinc-800/70">
                      {activeProfile.sources.map((src) => (
                        <tr key={src.source_id} className="hover:bg-zinc-900/40">
                          <td className="py-2 px-3 font-mono text-zinc-400">{src.priority}</td>
                          <td className="py-2 px-3">
                            <TierBadge tier={src.tier} />
                          </td>
                          <td className="py-2 px-3 font-mono text-zinc-200">{src.origin}</td>
                          <td className="py-2 px-3 font-mono text-zinc-300">{src.version}</td>
                          <td className="py-2 px-3">
                            <StatusBadge status={src.status} />
                          </td>
                          <td className="py-2 px-3 font-mono text-right text-zinc-300">
                            {src.symbol_count.toLocaleString()}
                          </td>
                          <td className="py-2 px-3 text-center">
                            <Switch.Root
                              checked={src.enabled}
                              onCheckedChange={(checked) =>
                                toggleSourceEnabledMutation.mutate({
                                  id: src.source_id,
                                  enabled: checked,
                                })
                              }
                              className="w-8 h-4 bg-zinc-800 data-[state=checked]:bg-emerald-600 rounded-full relative inline-flex items-center transition-colors"
                            >
                              <Switch.Thumb className="block w-3 h-3 bg-zinc-100 rounded-full transition-transform translate-x-0.5 data-[state=checked]:translate-x-[18px]" />
                            </Switch.Root>
                          </td>
                          <td className="py-2 px-3 text-right">
                            <button
                              type="button"
                              onClick={() => {
                                const match = allSources.find((s) => s.id === src.source_id);
                                if (match) toggleAttachSource(match, false);
                              }}
                              className="text-zinc-500 hover:text-rose-400 text-xs"
                            >
                              Detach
                            </button>
                          </td>
                        </tr>
                      ))}
                      {activeProfile.sources.length === 0 && (
                        <tr>
                          <td colSpan={8} className="py-6 text-center text-zinc-500">
                            No sources attached yet. Attach indexed sources below or run{' '}
                            <span className="font-mono">mc-mcp watch</span>.
                          </td>
                        </tr>
                      )}
                    </tbody>
                  </table>
                </div>
              </div>

              {/* Available Sources to Attach */}
              <div>
                <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400 mb-2">
                  Available Indexed Sources
                </h2>
                <div className="border border-zinc-800 overflow-x-auto">
                  <table className="w-full text-xs">
                    <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
                      <tr>
                        <th className="py-2 px-3 font-medium">Tier</th>
                        <th className="py-2 px-3 font-medium">Origin</th>
                        <th className="py-2 px-3 font-medium">Version</th>
                        <th className="py-2 px-3 font-medium">Status</th>
                        <th className="py-2 px-3 font-medium text-right">Symbols</th>
                        <th className="py-2 px-3 font-medium text-right">Attach</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-zinc-800/70">
                      {allSources
                        .filter((s) => !attachedIds.has(s.id))
                        .map((src) => (
                          <tr key={src.id} className="hover:bg-zinc-900/40">
                            <td className="py-2 px-3">
                              <TierBadge tier={src.tier} />
                            </td>
                            <td className="py-2 px-3 font-mono text-zinc-200">{src.origin}</td>
                            <td className="py-2 px-3 font-mono text-zinc-300">{src.version}</td>
                            <td className="py-2 px-3">
                              <StatusBadge status={src.status} />
                            </td>
                            <td className="py-2 px-3 font-mono text-right text-zinc-300">
                              {src.symbol_count.toLocaleString()}
                            </td>
                            <td className="py-2 px-3 text-right">
                              <button
                                type="button"
                                onClick={() => toggleAttachSource(src, true)}
                                className="px-2 py-0.5 text-xs bg-zinc-900 border border-zinc-700 text-emerald-300 hover:bg-zinc-800"
                              >
                                Attach
                              </button>
                            </td>
                          </tr>
                        ))}
                      {allSources.filter((s) => !attachedIds.has(s.id)).length === 0 && (
                        <tr>
                          <td colSpan={6} className="py-4 text-center text-zinc-500">
                            All indexed sources are already attached to this profile.
                          </td>
                        </tr>
                      )}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          </>
        ) : (
          <div className="flex-1 flex items-center justify-center text-sm text-zinc-500">
            Select or create a profile to configure sources.
          </div>
        )}
      </section>

      {/* Create Profile Modal */}
      <Dialog.Root open={createOpen} onOpenChange={setCreateOpen}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 bg-black/70 z-50" />
          <Dialog.Content className="fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-50 w-full max-w-md bg-zinc-950 border border-zinc-800 p-5">
            <div className="flex items-center justify-between mb-4">
              <Dialog.Title className="text-sm font-semibold text-zinc-100">
                Create Modding Profile
              </Dialog.Title>
              <Dialog.Close className="text-zinc-500 hover:text-zinc-200">
                <X className="w-4 h-4" />
              </Dialog.Close>
            </div>
            <form
              className="space-y-3"
              onSubmit={(e) => {
                e.preventDefault();
                createMutation.mutate();
              }}
            >
              <div>
                <label className="block text-xs text-zinc-400 mb-1">Profile Slug</label>
                <input
                  required
                  value={slugInput}
                  onChange={(e) => setSlugInput(e.target.value)}
                  placeholder="nomi-26-4"
                  className="w-full px-2.5 py-1.5 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                />
              </div>
              <div>
                <label className="block text-xs text-zinc-400 mb-1">Display Name</label>
                <input
                  required
                  value={nameInput}
                  onChange={(e) => setNameInput(e.target.value)}
                  placeholder="Nomi (MC 26.4)"
                  className="w-full px-2.5 py-1.5 text-xs bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                />
              </div>
              <div>
                <label className="block text-xs text-zinc-400 mb-1">Minecraft Version</label>
                <input
                  required
                  value={mcVerInput}
                  onChange={(e) => setMcVerInput(e.target.value)}
                  placeholder="26.4"
                  className="w-full px-2.5 py-1.5 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                />
              </div>
              <label className="flex items-center gap-2 text-xs text-zinc-300">
                <input
                  type="checkbox"
                  checked={isDefaultInput}
                  onChange={(e) => setIsDefaultInput(e.target.checked)}
                />
                Set as default MCP profile
              </label>
              {formError && <p className="text-xs text-rose-400">{formError}</p>}
              <div className="flex justify-end gap-2 pt-2">
                <Dialog.Close className="px-3 py-1.5 text-xs border border-zinc-800 text-zinc-400 hover:text-zinc-200">
                  Cancel
                </Dialog.Close>
                <button
                  type="submit"
                  disabled={createMutation.isPending}
                  className="px-3 py-1.5 text-xs bg-emerald-600 text-zinc-950 font-medium hover:bg-emerald-500 disabled:opacity-50"
                >
                  Create Profile
                </button>
              </div>
            </form>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>

      {/* Clone Profile Modal */}
      <Dialog.Root open={cloneOpen} onOpenChange={setCloneOpen}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 bg-black/70 z-50" />
          <Dialog.Content className="fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-50 w-full max-w-md bg-zinc-950 border border-zinc-800 p-5">
            <div className="flex items-center justify-between mb-3">
              <Dialog.Title className="text-sm font-semibold text-zinc-100">
                Clone Profile
              </Dialog.Title>
              <Dialog.Close className="text-zinc-500 hover:text-zinc-200">
                <X className="w-4 h-4" />
              </Dialog.Close>
            </div>
            {activeProfile && (() => {
              const workspaceCount = activeProfile.sources.filter(
                (s) => s.tier === 'workspace',
              ).length;
              const nonWorkspaceCount = activeProfile.sources.length - workspaceCount;
              const copyCount = cloneIncludeWorkspace
                ? activeProfile.sources.length
                : nonWorkspaceCount;
              return (
                <form
                  className="space-y-3"
                  onSubmit={(e) => {
                    e.preventDefault();
                    cloneMutation.mutate();
                  }}
                >
                  <p className="text-xs text-zinc-400">
                    Cloning{' '}
                    <span className="font-mono text-zinc-200">{activeProfile.slug}</span> — will
                    copy{' '}
                    <span className="font-mono text-emerald-300">{copyCount}</span> attached{' '}
                    {copyCount === 1 ? 'source' : 'sources'} and Knot config.
                  </p>
                  <div>
                    <label className="block text-xs text-zinc-400 mb-1">New Profile Slug</label>
                    <input
                      required
                      value={cloneSlugInput}
                      onChange={(e) => setCloneSlugInput(e.target.value)}
                      placeholder="next-mod-26-4"
                      className="w-full px-2.5 py-1.5 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                    />
                  </div>
                  <div>
                    <label className="block text-xs text-zinc-400 mb-1">Display Name</label>
                    <input
                      required
                      value={cloneNameInput}
                      onChange={(e) => setCloneNameInput(e.target.value)}
                      placeholder="Next Mod (MC 26.4)"
                      className="w-full px-2.5 py-1.5 text-xs bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                    />
                  </div>
                  <div>
                    <label className="block text-xs text-zinc-400 mb-1">Minecraft Version</label>
                    <input
                      required
                      value={cloneMcVerInput}
                      onChange={(e) => setCloneMcVerInput(e.target.value)}
                      placeholder="26.4"
                      className="w-full px-2.5 py-1.5 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                    />
                  </div>
                  {workspaceCount > 0 && (
                    <label className="flex items-center gap-2 text-xs text-zinc-300">
                      <input
                        type="checkbox"
                        checked={cloneIncludeWorkspace}
                        onChange={(e) => setCloneIncludeWorkspace(e.target.checked)}
                      />
                      Include workspace sources ({workspaceCount})
                    </label>
                  )}
                  <label className="flex items-center gap-2 text-xs text-zinc-300">
                    <input
                      type="checkbox"
                      checked={cloneIsDefaultInput}
                      onChange={(e) => setCloneIsDefaultInput(e.target.checked)}
                    />
                    Set as default MCP profile
                  </label>
                  {cloneFormError && <p className="text-xs text-rose-400">{cloneFormError}</p>}
                  <div className="flex justify-end gap-2 pt-2">
                    <Dialog.Close className="px-3 py-1.5 text-xs border border-zinc-800 text-zinc-400 hover:text-zinc-200">
                      Cancel
                    </Dialog.Close>
                    <button
                      type="submit"
                      disabled={cloneMutation.isPending}
                      className="px-3 py-1.5 text-xs bg-emerald-600 text-zinc-950 font-medium hover:bg-emerald-500 disabled:opacity-50"
                    >
                      Clone Profile
                    </button>
                  </div>
                </form>
              );
            })()}
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>

      {/* Client Config Slide-over */}
      <Dialog.Root open={configOpen} onOpenChange={setConfigOpen}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 bg-black/70 z-50" />
          <Dialog.Content className="fixed top-0 right-0 bottom-0 z-50 w-full max-w-xl bg-zinc-950 border-l border-zinc-800 flex flex-col">
            <div className="px-5 py-3.5 border-b border-zinc-800 flex items-center justify-between">
              <Dialog.Title className="text-sm font-semibold text-zinc-100">
                MCP Client Config — <span className="font-mono">{activeProfile?.slug}</span>
              </Dialog.Title>
              <Dialog.Close className="text-zinc-500 hover:text-zinc-200">
                <X className="w-4 h-4" />
              </Dialog.Close>
            </div>
            <div className="flex-1 overflow-y-auto p-5">
              {clientConfigQuery.data ? (
                <Tabs.Root defaultValue="t3_code" className="space-y-4">
                  <Tabs.List className="flex flex-wrap border-b border-zinc-800 text-xs">
                    {(['t3_code', 'zed', 'intellij', 'claude_code', 'watch'] as const).map((tab) => (
                      <Tabs.Trigger
                        key={tab}
                        value={tab}
                        className="px-3 py-2 text-zinc-400 border-b-2 border-transparent data-[state=active]:border-emerald-400 data-[state=active]:text-zinc-100"
                      >
                        {tab === 't3_code'
                          ? 'T3 Code'
                          : tab === 'zed'
                            ? 'Zed'
                            : tab === 'intellij'
                              ? 'IntelliJ IDEA'
                              : tab === 'claude_code'
                                ? 'Claude Code'
                                : 'mc-mcp watch'}
                      </Tabs.Trigger>
                    ))}
                  </Tabs.List>

                  {(['t3_code', 'zed', 'intellij', 'claude_code'] as const).map((key) => {
                    const formatted = JSON.stringify(clientConfigQuery.data[key], null, 2);
                    return (
                      <Tabs.Content key={key} value={key} className="space-y-3">
                        {key === 't3_code' && (
                          <div className="p-3 bg-zinc-900/60 border border-zinc-800 text-xs space-y-1.5 text-zinc-300">
                            <div className="text-zinc-400">
                              In T3 Code (<span className="font-mono text-zinc-200">Settings → MCP Servers</span>), add a Streamable HTTP server:
                            </div>
                            <div className="font-mono text-[11px] space-y-1">
                              <div>
                                <span className="text-zinc-500">Name: </span>
                                <span className="text-emerald-300">
                                  mc-mcp-{clientConfigQuery.data.profile_slug}
                                </span>
                              </div>
                              <div className="break-all">
                                <span className="text-zinc-500">URL: </span>
                                <span className="text-zinc-100">
                                  {clientConfigQuery.data.mcp_url}
                                </span>
                              </div>
                              <div>
                                <span className="text-zinc-500">Header: </span>
                                <span className="text-zinc-100">
                                  Authorization: Bearer {'${MC_MCP_TOKEN}'}
                                </span>
                              </div>
                            </div>
                          </div>
                        )}
                        <div className="flex justify-end">
                          <button
                            type="button"
                            onClick={() => copyText(key, formatted)}
                            className="inline-flex items-center gap-1 px-2 py-1 text-xs border border-zinc-700 text-zinc-200 hover:bg-zinc-900"
                          >
                            {copiedKey === key ? (
                              <>
                                <Check className="w-3 h-3 text-emerald-400" /> Copied
                              </>
                            ) : (
                              <>
                                <Copy className="w-3 h-3" /> Copy JSON
                              </>
                            )}
                          </button>
                        </div>
                        <pre className="p-3 bg-zinc-900 border border-zinc-800 text-xs font-mono text-zinc-200 overflow-x-auto">
                          {formatted}
                        </pre>
                      </Tabs.Content>
                    );
                  })}

                  <Tabs.Content value="watch" className="space-y-2">
                    <div className="flex justify-end">
                      <button
                        type="button"
                        onClick={() => copyText('watch', clientConfigQuery.data.watch_command)}
                        className="inline-flex items-center gap-1 px-2 py-1 text-xs border border-zinc-700 text-zinc-200 hover:bg-zinc-900"
                      >
                        {copiedKey === 'watch' ? (
                          <>
                            <Check className="w-3 h-3 text-emerald-400" /> Copied
                          </>
                        ) : (
                          <>
                            <Copy className="w-3 h-3" /> Copy Command
                          </>
                        )}
                      </button>
                    </div>
                    <pre className="p-3 bg-zinc-900 border border-zinc-800 text-xs font-mono text-emerald-300 overflow-x-auto whitespace-pre-wrap">
                      {clientConfigQuery.data.watch_command}
                    </pre>
                  </Tabs.Content>
                </Tabs.Root>
              ) : (
                <p className="text-xs text-zinc-500">Loading client snippets...</p>
              )}
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}

export function TierBadge({ tier }: { tier: string }) {
  const styles =
    tier === 'workspace'
      ? 'bg-sky-500/15 text-sky-300 border-sky-500/30'
      : tier === 'maven'
        ? 'bg-violet-500/15 text-violet-300 border-violet-500/30'
        : 'bg-emerald-500/15 text-emerald-300 border-emerald-500/30';
  return (
    <span className={`font-mono text-[10px] uppercase px-1.5 py-0.5 border ${styles}`}>
      {tier}
    </span>
  );
}

export function StatusBadge({ status }: { status: string }) {
  const styles =
    status === 'ready' || status === 'succeeded'
      ? 'bg-emerald-500/15 text-emerald-300 border-emerald-500/30'
      : status === 'indexing' || status === 'running' || status === 'queued'
        ? 'bg-amber-500/15 text-amber-300 border-amber-500/30'
        : status === 'failed'
          ? 'bg-rose-500/15 text-rose-300 border-rose-500/30'
          : status === 'cancelled'
            ? 'bg-zinc-800/90 text-zinc-400 border-zinc-700'
            : 'bg-zinc-800 text-zinc-400 border-zinc-700';
  return (
    <span className={`font-mono text-[10px] uppercase px-1.5 py-0.5 border ${styles}`}>
      {status.replace('_', ' ')}
    </span>
  );
}
