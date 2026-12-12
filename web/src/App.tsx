import { useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Home,
  Layers,
  Box,
  Package,
  Search,
  ShieldCheck,
  Settings,
  LogOut,
  Activity,
  Lock,
} from 'lucide-react';
import {
  api,
  clearStoredToken,
  getStoredToken,
  setStoredToken,
  subscribeJobStream,
  type JobRecord,
} from './api/client';
import { HomePage, type AppNavTab } from './pages/HomePage';
import { ProfilesPage } from './pages/ProfilesPage';
import { MinecraftPage } from './pages/MinecraftPage';
import { MavenPage } from './pages/MavenPage';
import { ExplorerPage } from './pages/ExplorerPage';
import { ValidatorPage } from './pages/ValidatorPage';
import { SettingsPage } from './pages/SettingsPage';
import { JobDrawer } from './components/JobDrawer';

export function App() {
  const qc = useQueryClient();
  const [token, setToken] = useState<string | null>(() => getStoredToken());
  const [tokenInput, setTokenInput] = useState('');
  const [authError, setAuthError] = useState<string | null>(null);
  const [verifying, setVerifying] = useState(false);

  const [tab, setTab] = useState<AppNavTab>('home');
  const [selectedSlug, setSelectedSlug] = useState<string | null>(null);
  const [jobs, setJobs] = useState<JobRecord[]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);

  const profilesQuery = useQuery({
    queryKey: ['profiles'],
    queryFn: () => api.listProfiles(),
    enabled: Boolean(token),
    retry: false,
  });

  // Auto-select default or first profile
  useEffect(() => {
    const list = profilesQuery.data?.profiles;
    if (!list || list.length === 0) return;
    if (!selectedSlug || !list.some((p) => p.slug === selectedSlug)) {
      const def = list.find((p) => p.is_default) ?? list[0];
      if (def) setSelectedSlug(def.slug);
    }
  }, [profilesQuery.data, selectedSlug]);

  // Clear invalid token on 401
  useEffect(() => {
    if (profilesQuery.error && 'status' in profilesQuery.error) {
      const status = (profilesQuery.error as { status?: number }).status;
      if (status === 401) {
        clearStoredToken();
        setToken(null);
        setAuthError('Session token rejected (401 Unauthorized).');
      }
    }
  }, [profilesQuery.error]);

  // Live SSE job progress subscription
  useEffect(() => {
    if (!token) return;
    return subscribeJobStream(
      (snapshot) => setJobs(snapshot),
      (updated) => {
        setJobs((prev) => {
          const idx = prev.findIndex((j) => j.id === updated.id);
          if (idx === -1) return [updated, ...prev].slice(0, 50);
          const next = [...prev];
          next[idx] = updated;
          return next;
        });
        if (updated.status === 'succeeded' || updated.status === 'failed') {
          void qc.invalidateQueries({ queryKey: ['sources'] });
          void qc.invalidateQueries({ queryKey: ['profiles'] });
          void qc.invalidateQueries({ queryKey: ['mc-manifest'] });
        }
      },
    );
  }, [token, qc]);

  const handleLogin = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = tokenInput.trim();
    if (!trimmed) return;
    setVerifying(true);
    setAuthError(null);
    try {
      await api.listProfiles(trimmed);
      setStoredToken(trimmed);
      setToken(trimmed);
      setTokenInput('');
    } catch (err) {
      setAuthError((err as Error).message || 'Authentication failed');
    } finally {
      setVerifying(false);
    }
  };

  if (!token) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-zinc-950 p-4">
        <form
          onSubmit={(e) => void handleLogin(e)}
          className="w-full max-w-sm border border-zinc-800 bg-zinc-950 p-6 space-y-4"
        >
          <div className="flex items-center gap-2.5">
            <Lock className="w-4 h-4 text-emerald-400" />
            <div>
              <h1 className="text-sm font-semibold text-zinc-100">mc-mcp Control Plane</h1>
              <p className="text-[11px] text-zinc-500">
                Enter your Admin or API Bearer token to continue
              </p>
            </div>
          </div>

          <input
            type="password"
            required
            autoFocus
            value={tokenInput}
            onChange={(e) => setTokenInput(e.target.value)}
            placeholder="Bearer token"
            className="w-full px-3 py-2 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
          />

          {authError && <p className="text-xs text-rose-400">{authError}</p>}

          <button
            type="submit"
            disabled={verifying}
            className="w-full py-2 text-xs font-medium bg-emerald-600 text-zinc-950 hover:bg-emerald-500 disabled:opacity-50"
          >
            {verifying ? 'Verifying...' : 'Authenticate'}
          </button>
        </form>
      </div>
    );
  }

  const activeJobsCount = jobs.filter(
    (j) => j.status === 'queued' || j.status === 'running',
  ).length;
  const profiles = profilesQuery.data?.profiles ?? [];

  const navItems: { id: AppNavTab; label: string; icon: React.ReactNode }[] = [
    { id: 'home', label: 'Overview', icon: <Home className="w-3.5 h-3.5" /> },
    { id: 'profiles', label: 'Profiles', icon: <Layers className="w-3.5 h-3.5" /> },
    { id: 'minecraft', label: 'Minecraft', icon: <Box className="w-3.5 h-3.5" /> },
    { id: 'maven', label: 'Maven & Mods', icon: <Package className="w-3.5 h-3.5" /> },
    { id: 'explorer', label: 'Explorer', icon: <Search className="w-3.5 h-3.5" /> },
    { id: 'validator', label: 'Validator', icon: <ShieldCheck className="w-3.5 h-3.5" /> },
    { id: 'settings', label: 'Settings', icon: <Settings className="w-3.5 h-3.5" /> },
  ];

  return (
    <div className="min-h-screen flex flex-col bg-zinc-950 text-zinc-100">
      {/* Top Navigation Bar */}
      <header className="h-12 px-4 border-b border-zinc-800 flex items-center justify-between gap-4 bg-zinc-950 shrink-0">
        <div className="flex items-center gap-6">
          <button
            type="button"
            onClick={() => setTab('home')}
            className="flex items-center gap-2 font-mono text-xs font-semibold tracking-tight hover:text-emerald-300 transition-colors"
          >
            <span className="w-2 h-2 bg-emerald-400 inline-block" />
            <span>mc-mcp</span>
          </button>

          <nav className="flex items-center gap-1">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs transition-colors ${
                  tab === item.id
                    ? 'bg-zinc-900 text-emerald-300 border border-zinc-800'
                    : 'text-zinc-400 hover:text-zinc-200 border border-transparent'
                }`}
              >
                {item.icon}
                <span>{item.label}</span>
              </button>
            ))}
          </nav>
        </div>

        <div className="flex items-center gap-3">
          {profiles.length > 0 && (
            <select
              value={selectedSlug ?? ''}
              onChange={(e) => setSelectedSlug(e.target.value)}
              className="px-2 py-1 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-200"
              title="Active Profile"
            >
              {profiles.map((p) => (
                <option key={p.id} value={p.slug}>
                  {p.slug} (MC {p.mc_version})
                </option>
              ))}
            </select>
          )}

          <button
            type="button"
            onClick={() => setDrawerOpen((o) => !o)}
            className="inline-flex items-center gap-1.5 px-2 py-1 text-xs font-mono border border-zinc-800 text-zinc-300 hover:bg-zinc-900"
            title="Toggle live jobs drawer"
          >
            <Activity
              className={`w-3.5 h-3.5 ${activeJobsCount > 0 ? 'text-emerald-400 animate-pulse' : 'text-zinc-500'}`}
            />
            <span>{activeJobsCount}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              clearStoredToken();
              setToken(null);
            }}
            className="p-1.5 text-zinc-500 hover:text-zinc-200"
            title="Sign out"
          >
            <LogOut className="w-3.5 h-3.5" />
          </button>
        </div>
      </header>

      {/* Active Page */}
      <main className="flex-1 min-h-0">
        {tab === 'home' && (
          <HomePage selectedProfileSlug={selectedSlug} onNavigate={setTab} />
        )}
        {tab === 'profiles' && (
          <ProfilesPage selectedSlug={selectedSlug} onSelectSlug={setSelectedSlug} />
        )}
        {tab === 'minecraft' && <MinecraftPage jobs={jobs} />}
        {tab === 'maven' && <MavenPage selectedProfileSlug={selectedSlug} />}
        {tab === 'explorer' && <ExplorerPage profileSlug={selectedSlug} />}
        {tab === 'validator' && <ValidatorPage profileSlug={selectedSlug} />}
        {tab === 'settings' && <SettingsPage jobs={jobs} />}
      </main>

      {/* Global Live SSE Job Drawer */}
      <JobDrawer jobs={jobs} open={drawerOpen} onToggle={() => setDrawerOpen((o) => !o)} />
    </div>
  );
}
