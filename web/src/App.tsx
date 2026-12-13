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
  LogIn,
  Activity,
  Lock,
  Key,
  ChevronDown,
  ChevronUp,
  Loader2,
} from 'lucide-react';
import {
  api,
  clearStoredToken,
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
import { UserAvatar } from './components/UserAvatar';

export function App() {
  const qc = useQueryClient();
  const [tokenInput, setTokenInput] = useState('');
  const [showTokenForm, setShowTokenForm] = useState(false);
  const [authError, setAuthError] = useState<string | null>(() => {
    const params = new URLSearchParams(window.location.search);
    return params.get('auth_error');
  });
  const [verifying, setVerifying] = useState(false);

  const [tab, setTab] = useState<AppNavTab>('home');
  const [selectedSlug, setSelectedSlug] = useState<string | null>(null);
  const [jobs, setJobs] = useState<JobRecord[]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);

  // Strip ?auth_error=... from URL bar after capturing it
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    if (params.has('auth_error')) {
      params.delete('auth_error');
      const qs = params.toString();
      const nextUrl = `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`;
      window.history.replaceState({}, '', nextUrl);
    }
  }, []);

  const authConfigQuery = useQuery({
    queryKey: ['auth-config'],
    queryFn: () => api.getAuthConfig(),
    retry: false,
    staleTime: 60_000,
  });

  const authMeQuery = useQuery({
    queryKey: ['auth-me'],
    queryFn: () => api.getAuthMe(),
    retry: false,
  });

  const isAuthenticated = Boolean(authMeQuery.data?.authenticated);
  const currentUser = authMeQuery.data?.user ?? null;
  const oidcEnabled = Boolean(authConfigQuery.data?.oidc_enabled);
  const oidcProviderName = authConfigQuery.data?.oidc_provider_name ?? 'OIDC';
  const localWorkersEnabled = authConfigQuery.data?.local_workers ?? true;

  const profilesQuery = useQuery({
    queryKey: ['profiles'],
    queryFn: () => api.listProfiles(),
    enabled: isAuthenticated,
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

  // Clear invalid session/token on 401
  useEffect(() => {
    if (profilesQuery.error && 'status' in profilesQuery.error) {
      const status = (profilesQuery.error as { status?: number }).status;
      if (status === 401) {
        clearStoredToken();
        setAuthError('Session expired or rejected (401 Unauthorized).');
        void qc.invalidateQueries({ queryKey: ['auth-me'] });
      }
    }
  }, [profilesQuery.error, qc]);

  // Live SSE job progress subscription
  useEffect(() => {
    if (!isAuthenticated) return;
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
        if (
          updated.status === 'succeeded' ||
          updated.status === 'failed' ||
          updated.status === 'cancelled'
        ) {
          void qc.invalidateQueries({ queryKey: ['sources'] });
          void qc.invalidateQueries({ queryKey: ['profiles'] });
          void qc.invalidateQueries({ queryKey: ['mc-manifest'] });
        }
      },
    );
  }, [isAuthenticated, qc]);

  const handleTokenLogin = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = tokenInput.trim();
    if (!trimmed) return;
    setVerifying(true);
    setAuthError(null);
    try {
      const me = await api.getAuthMe(trimmed);
      if (!me.authenticated) {
        setAuthError('Invalid or insufficient Bearer token.');
        return;
      }
      setStoredToken(trimmed);
      setTokenInput('');
      qc.setQueryData(['auth-me'], me);
    } catch (err) {
      setAuthError((err as Error).message || 'Authentication failed');
    } finally {
      setVerifying(false);
    }
  };

  const handleLogout = async () => {
    try {
      await api.logout();
    } catch {
      // ignore network error on logout
    }
    clearStoredToken();
    setJobs([]);
    setSelectedSlug(null);
    qc.clear();
    qc.setQueryData(['auth-me'], { authenticated: false });
    void qc.invalidateQueries({ queryKey: ['auth-config'] });
  };

  if (authMeQuery.isPending) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-zinc-950 text-zinc-400 text-xs gap-2">
        <Loader2 className="w-4 h-4 text-emerald-400 animate-spin" />
        <span>Checking session...</span>
      </div>
    );
  }

  if (!isAuthenticated) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-zinc-950 p-4">
        <div className="w-full max-w-sm border border-zinc-800 bg-zinc-950 p-6 space-y-5">
          <div className="flex items-center gap-2.5">
            <Lock className="w-4 h-4 text-emerald-400 shrink-0" />
            <div>
              <h1 className="text-sm font-semibold text-zinc-100">mc-mcp Control Plane</h1>
              <p className="text-[11px] text-zinc-500">
                {oidcEnabled
                  ? `Sign in with ${oidcProviderName} or use an API token`
                  : 'Enter your Admin or API Bearer token to continue'}
              </p>
            </div>
          </div>

          {authError && (
            <div className="p-2.5 border border-rose-500/40 bg-rose-950/30 text-xs text-rose-300">
              {authError}
            </div>
          )}

          {oidcEnabled && (
            <a
              href="/api/auth/oidc/login"
              className="w-full py-2.5 px-3 text-xs font-medium bg-emerald-600 text-zinc-950 hover:bg-emerald-500 transition-colors inline-flex items-center justify-center gap-2"
            >
              <LogIn className="w-3.5 h-3.5" />
              <span>Sign in with {oidcProviderName}</span>
            </a>
          )}

          {oidcEnabled ? (
            <div className="pt-1 border-t border-zinc-800/80 space-y-3">
              <button
                type="button"
                onClick={() => setShowTokenForm((v) => !v)}
                className="w-full flex items-center justify-between text-[11px] text-zinc-400 hover:text-zinc-200 transition-colors"
              >
                <span className="inline-flex items-center gap-1.5">
                  <Key className="w-3 h-3" />
                  Use Bearer token instead
                </span>
                {showTokenForm ? (
                  <ChevronUp className="w-3.5 h-3.5" />
                ) : (
                  <ChevronDown className="w-3.5 h-3.5" />
                )}
              </button>

              {showTokenForm && (
                <form onSubmit={(e) => void handleTokenLogin(e)} className="space-y-3">
                  <input
                    type="password"
                    required
                    value={tokenInput}
                    onChange={(e) => setTokenInput(e.target.value)}
                    placeholder="Bearer token"
                    className="w-full px-3 py-2 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
                  />
                  <button
                    type="submit"
                    disabled={verifying}
                    className="w-full py-2 text-xs font-medium border border-zinc-700 bg-zinc-900 text-zinc-200 hover:bg-zinc-800 disabled:opacity-50"
                  >
                    {verifying ? 'Verifying...' : 'Authenticate with Token'}
                  </button>
                </form>
              )}
            </div>
          ) : (
            <form onSubmit={(e) => void handleTokenLogin(e)} className="space-y-4">
              <input
                type="password"
                required
                autoFocus
                value={tokenInput}
                onChange={(e) => setTokenInput(e.target.value)}
                placeholder="Bearer token"
                className="w-full px-3 py-2 text-xs font-mono bg-zinc-900 border border-zinc-800 text-zinc-100 focus:outline-none focus:border-emerald-500"
              />
              <button
                type="submit"
                disabled={verifying}
                className="w-full py-2 text-xs font-medium bg-emerald-600 text-zinc-950 hover:bg-emerald-500 disabled:opacity-50"
              >
                {verifying ? 'Verifying...' : 'Authenticate'}
              </button>
            </form>
          )}
        </div>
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
        <div className="flex items-center gap-6 min-w-0">
          <button
            type="button"
            onClick={() => setTab('home')}
            className="flex items-center gap-2 font-mono text-xs font-semibold tracking-tight hover:text-emerald-300 transition-colors shrink-0"
          >
            <span className="w-2 h-2 bg-emerald-400 inline-block" />
            <span>mc-mcp</span>
          </button>

          <nav className="flex items-center gap-1 overflow-x-auto">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs transition-colors shrink-0 ${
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

        <div className="flex items-center gap-3 shrink-0">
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

          {currentUser && (
            <button
              type="button"
              onClick={() => setTab('settings')}
              className="flex items-center gap-2 pl-1.5 pr-2.5 py-1 border border-zinc-800 bg-zinc-900/60 hover:bg-zinc-900 transition-colors text-left"
              title={
                currentUser.email
                  ? `${currentUser.name} (${currentUser.email}) — Admin`
                  : `${currentUser.name} — Admin`
              }
            >
              <UserAvatar name={currentUser.name} avatarUrl={currentUser.avatar_url} size="sm" />
              <div className="hidden sm:flex flex-col leading-tight max-w-[160px]">
                <span className="text-[11px] font-medium text-zinc-100 truncate">
                  {currentUser.name}
                </span>
                {currentUser.email && (
                  <span className="text-[10px] text-zinc-400 truncate">
                    {currentUser.email}
                  </span>
                )}
              </div>
            </button>
          )}

          <button
            type="button"
            onClick={() => void handleLogout()}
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
        {tab === 'minecraft' && (
          <MinecraftPage jobs={jobs} localWorkersEnabled={localWorkersEnabled} />
        )}
        {tab === 'maven' && <MavenPage selectedProfileSlug={selectedSlug} jobs={jobs} />}
        {tab === 'explorer' && <ExplorerPage profileSlug={selectedSlug} />}
        {tab === 'validator' && <ValidatorPage profileSlug={selectedSlug} />}
        {tab === 'settings' && (
          <SettingsPage
            jobs={jobs}
            authMe={authMeQuery.data}
            oidcProviderName={oidcProviderName}
          />
        )}
      </main>

      {/* Global Live SSE Job Drawer */}
      <JobDrawer jobs={jobs} open={drawerOpen} onToggle={() => setDrawerOpen((o) => !o)} />
    </div>
  );
}
