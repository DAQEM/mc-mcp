import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowRight,
  Box,
  Check,
  Copy,
  Layers,
  Package,
  Search,
  Settings,
  ShieldCheck,
  Terminal,
} from 'lucide-react';
import { api } from '../api/client';

export type AppNavTab =
  | 'home'
  | 'profiles'
  | 'minecraft'
  | 'maven'
  | 'explorer'
  | 'validator'
  | 'settings';

interface HomePageProps {
  selectedProfileSlug: string | null;
  onNavigate: (tab: AppNavTab) => void;
}

const MCP_TOOLS = [
  {
    name: 'search_symbols',
    params: 'query, tier?, origin?, kind?, limit?',
    description:
      'Ranked fuzzy + full-text search across classes, records, interfaces, fields, and methods respecting workspace > maven > vanilla priority.',
  },
  {
    name: 'get_source',
    params: 'fqcn, member?, source_origin?, start_line?, end_line?',
    description:
      'Returns numbered Java source code from live workspace files or cached -sources.jar. Slices strictly to a single member + Javadoc when member is provided.',
  },
  {
    name: 'inspect_bytecode',
    params: 'fqcn, source_origin?, include_inherited?',
    description:
      'Reads exact Java 25 bytecode metadata: access flags, superclass chain, interfaces, record components, fields, and exact JVM method/constructor descriptors.',
  },
  {
    name: 'validate_hooks',
    params: 'loader?, origin?',
    description:
      'Validates Mixins (@Mixin/@Shadow/@Accessor/@Invoker/@Inject), Fabric Access Wideners v2, and NeoForge Access Transformers against bytecode, returning suggested valid descriptors.',
  },
  {
    name: 'diff_versions',
    params: 'origin, from_version, to_version, package_filter?, check_profile_impact?',
    description:
      'Computes removed types, removed members, descriptor changes, and visibility changes between two indexed versions and cross-references impacted hooks & workspace files.',
  },
  {
    name: 'resolve_knot_modules',
    params: 'service_fqcn?, loader?',
    description:
      'Aggregates META-INF/services/* bindings, fabric.mod.json / neoforge.mods.toml entrypoints, and platform annotations to detect missing Fabric/NeoForge parity.',
  },
  {
    name: 'search_resources',
    params: 'query, namespace?, category?, limit?',
    description:
      'Searches assets/ and data/ files including lang translation keys, tags, recipes, loot tables, models, and blockstates across enabled profile sources.',
  },
  {
    name: 'sync_maven_artifact',
    params: 'repository_name, group_id, artifact_id, version?, attach_to_profile?, force?',
    description:
      'Resolves the latest version (if omitted), enqueues async indexing of -sources.jar + .jar, and optionally attaches the indexed artifact to the active Profile.',
  },
] as const;

export function HomePage({ selectedProfileSlug, onNavigate }: HomePageProps) {
  const [copiedUrl, setCopiedUrl] = useState(false);

  const profilesQuery = useQuery({
    queryKey: ['profiles'],
    queryFn: () => api.listProfiles(),
  });
  const sourcesQuery = useQuery({
    queryKey: ['sources'],
    queryFn: () => api.listSources(),
  });

  const profiles = profilesQuery.data?.profiles ?? [];
  const sources = sourcesQuery.data?.sources ?? [];
  const readySources = sources.filter((s) => s.status === 'ready');
  const readyVanilla = readySources.filter((s) => s.tier === 'vanilla');
  const readyMaven = readySources.filter((s) => s.tier === 'maven');
  const readyWorkspace = readySources.filter((s) => s.tier === 'workspace');
  const totalSymbols = readySources.reduce((acc, s) => acc + s.symbol_count, 0);

  const defaultProfile = profiles.find((p) => p.is_default);
  const activeSlug = selectedProfileSlug ?? defaultProfile?.slug ?? 'default';
  const origin = typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:8080';
  const mcpEndpoint = `${origin}/mcp?profile=${activeSlug}`;

  const copyEndpoint = () => {
    void navigator.clipboard.writeText(mcpEndpoint);
    setCopiedUrl(true);
    setTimeout(() => setCopiedUrl(false), 1500);
  };

  return (
    <div className="p-6 max-w-6xl mx-auto space-y-8 pb-16">
      {/* Hero Header */}
      <section className="border-b border-zinc-800 pb-5 space-y-2">
        <div className="flex items-center justify-between gap-4 flex-wrap">
          <div>
            <h1 className="text-lg font-semibold text-zinc-100 tracking-tight">
              mc-mcp — Remote Minecraft 26.x Modding MCP Server
            </h1>
            <p className="text-xs text-zinc-400 mt-1 max-w-3xl leading-relaxed">
              Self-hosted Model Context Protocol (MCP) server and index engine purpose-built for
              dual-loader (<span className="text-zinc-200">Fabric + NeoForge + Knot</span>) modding
              on unobfuscated <span className="text-zinc-200">Minecraft 26.x</span> (Java 25
              bytecode). Gives AI coding agents in T3 Code, Zed, IntelliJ IDEA, and Claude Code
              instant access to decompiled vanilla sources, Maven/Reposilite libraries, your live
              uncommitted workspace edits, bytecode descriptors, and Mixin/AW/AT validation.
            </p>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => onNavigate('profiles')}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium bg-emerald-600 text-zinc-950 hover:bg-emerald-500"
            >
              Manage Profiles <ArrowRight className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={() => onNavigate('explorer')}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs border border-zinc-700 text-zinc-200 hover:bg-zinc-900"
            >
              <Search className="w-3.5 h-3.5" /> Symbol Explorer
            </button>
          </div>
        </div>
      </section>

      {/* Live Server Status Strip */}
      <section className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 border border-zinc-800 divide-y sm:divide-y-0 sm:divide-x divide-zinc-800">
        <div className="p-3.5">
          <div className="text-[11px] uppercase tracking-wider text-zinc-500">Profiles</div>
          <div className="mt-1 flex items-baseline gap-2">
            <span className="text-xl font-mono font-semibold text-zinc-100">{profiles.length}</span>
            <span className="text-xs font-mono text-zinc-500 truncate">
              {defaultProfile ? `default: ${defaultProfile.slug}` : 'no default set'}
            </span>
          </div>
        </div>

        <div className="p-3.5">
          <div className="text-[11px] uppercase tracking-wider text-zinc-500">
            Minecraft 26.x Ready
          </div>
          <div className="mt-1 flex items-baseline gap-2">
            <span className="text-xl font-mono font-semibold text-emerald-400">
              {readyVanilla.length}
            </span>
            <span className="text-xs font-mono text-zinc-500 truncate">
              {readyVanilla.map((s) => s.version).join(', ') || 'none indexed yet'}
            </span>
          </div>
        </div>

        <div className="p-3.5">
          <div className="text-[11px] uppercase tracking-wider text-zinc-500">Indexed Symbols</div>
          <div className="mt-1 flex items-baseline gap-2">
            <span className="text-xl font-mono font-semibold text-zinc-100">
              {totalSymbols.toLocaleString()}
            </span>
            <span className="text-xs font-mono text-zinc-500">
              {readyMaven.length} maven · {readyWorkspace.length} ws
            </span>
          </div>
        </div>

        <div className="p-3.5 flex flex-col justify-between">
          <div className="text-[11px] uppercase tracking-wider text-zinc-500">MCP Endpoint</div>
          <div className="mt-1 flex items-center gap-1.5">
            <code
              className="text-[11px] font-mono text-emerald-300 truncate flex-1"
              title={mcpEndpoint}
            >
              {mcpEndpoint}
            </code>
            <button
              type="button"
              onClick={copyEndpoint}
              className="p-1 border border-zinc-800 text-zinc-400 hover:text-zinc-100 hover:bg-zinc-900 shrink-0"
              title="Copy MCP URL"
            >
              {copiedUrl ? (
                <Check className="w-3 h-3 text-emerald-400" />
              ) : (
                <Copy className="w-3 h-3" />
              )}
            </button>
          </div>
        </div>
      </section>

      {/* Step-by-Step Quickstart */}
      <section className="space-y-3">
        <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
          How to Use mc-mcp (Quickstart)
        </h2>
        <div className="border border-zinc-800 divide-y divide-zinc-800/80 text-xs">
          <div className="p-3.5 flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <span className="font-mono text-emerald-400 font-semibold w-5 shrink-0">01</span>
              <div>
                <div className="font-medium text-zinc-100">Index a Vanilla Minecraft 26.x version</div>
                <p className="text-zinc-400 mt-0.5 leading-relaxed">
                  Open the <span className="text-zinc-200">Minecraft</span> tab and click{' '}
                  <span className="font-mono text-emerald-300">Load</span> on a 26.x release. The
                  server downloads Mojang&apos;s official unobfuscated <span className="font-mono">client.jar</span>,
                  indexes all Java 25 bytecode descriptors via <span className="font-mono">ristretto_classfile</span>,
                  decompiles sources with Vineflower 1.12.0, and enriches line spans &amp; resources.
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => onNavigate('minecraft')}
              className="inline-flex items-center gap-1 px-2.5 py-1 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 shrink-0"
            >
              <Box className="w-3 h-3" /> Minecraft
            </button>
          </div>

          <div className="p-3.5 flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <span className="font-mono text-emerald-400 font-semibold w-5 shrink-0">02</span>
              <div>
                <div className="font-medium text-zinc-100">
                  Index Maven / Reposilite Dependencies
                </div>
                <p className="text-zinc-400 mt-0.5 leading-relaxed">
                  Open <span className="text-zinc-200">Maven &amp; Mods</span> to browse{' '}
                  <span className="font-mono">maven.daqem.com</span> (<span className="font-mono">daqem-releases</span>{' '}
                  &amp; <span className="font-mono">daqem-snapshots</span>) live or enter any{' '}
                  <span className="font-mono">group:artifact[:version]</span> for Fabric, NeoForge,
                  Knot, or custom repositories added in Settings. Both <span className="font-mono">-sources.jar</span>{' '}
                  and compiled <span className="font-mono">.jar</span> are merged for full Javadocs + exact descriptors.
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => onNavigate('maven')}
              className="inline-flex items-center gap-1 px-2.5 py-1 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 shrink-0"
            >
              <Package className="w-3 h-3" /> Maven &amp; Mods
            </button>
          </div>

          <div className="p-3.5 flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <span className="font-mono text-emerald-400 font-semibold w-5 shrink-0">03</span>
              <div>
                <div className="font-medium text-zinc-100">Create a Profile &amp; Attach Sources</div>
                <p className="text-zinc-400 mt-0.5 leading-relaxed">
                  Open <span className="text-zinc-200">Profiles</span> and create one per mod project
                  (for example <span className="font-mono">nomi-26-4</span>). Attach the Vanilla
                  Minecraft version and Maven libraries that project targets. Marking one profile as{' '}
                  <span className="font-mono text-emerald-300">default</span> lets MCP clients omit{' '}
                  <span className="font-mono">?profile=&lt;slug&gt;</span>.
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => onNavigate('profiles')}
              className="inline-flex items-center gap-1 px-2.5 py-1 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 shrink-0"
            >
              <Layers className="w-3 h-3" /> Profiles
            </button>
          </div>

          <div className="p-3.5 flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <span className="font-mono text-emerald-400 font-semibold w-5 shrink-0">04</span>
              <div>
                <div className="font-medium text-zinc-100">
                  Connect T3 Code, Zed, IntelliJ IDEA, or Claude Code
                </div>
                <p className="text-zinc-400 mt-0.5 leading-relaxed">
                  In <span className="text-zinc-200">Profiles</span>, click{' '}
                  <span className="font-mono text-zinc-200">Client Config</span> to copy ready-made
                  Streamable HTTP MCP settings for <span className="text-zinc-200">T3 Code</span>,{' '}
                  <span className="text-zinc-200">Zed</span>,{' '}
                  <span className="text-zinc-200">IntelliJ IDEA</span>, and{' '}
                  <span className="text-zinc-200">Claude Code</span>. Create dedicated scoped tokens
                  under <span className="text-zinc-200">Settings</span> instead of sharing your
                  admin token.
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => onNavigate('settings')}
              className="inline-flex items-center gap-1 px-2.5 py-1 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 shrink-0"
            >
              <Settings className="w-3 h-3" /> Tokens
            </button>
          </div>

          <div className="p-3.5 flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <span className="font-mono text-emerald-400 font-semibold w-5 shrink-0">05</span>
              <div>
                <div className="font-medium text-zinc-100">
                  (Optional) Stream Local Uncommitted Edits with <span className="font-mono">mc-mcp watch</span>
                </div>
                <p className="text-zinc-400 mt-0.5 leading-relaxed">
                  Run the watcher CLI on your workstation inside your multi-loader mod repo (with{' '}
                  <span className="font-mono">common/</span>, <span className="font-mono">fabric/</span>,{' '}
                  <span className="font-mono">neoforge/</span>). It diffs SHA-256 hashes on startup,
                  pushes saved edits within 300ms, automatically shadows published Maven classes of
                  the same FQCN, and enables live Mixin / Access Widener / Knot parity validation.
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => onNavigate('validator')}
              className="inline-flex items-center gap-1 px-2.5 py-1 border border-zinc-700 text-zinc-200 hover:bg-zinc-900 shrink-0"
            >
              <ShieldCheck className="w-3 h-3" /> Validator
            </button>
          </div>
        </div>
      </section>

      {/* Core Concepts Glossary */}
      <section className="space-y-3">
        <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
          Core Concepts — What Everything Is
        </h2>
        <div className="grid grid-cols-1 md:grid-cols-2 border border-zinc-800 divide-y md:divide-y-0 md:divide-x divide-zinc-800 text-xs">
          <div className="divide-y divide-zinc-800">
            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">Profiles</h3>
              <p className="text-zinc-400 leading-relaxed">
                A <span className="text-zinc-200">Profile</span> represents one modding workspace
                (for example, <span className="font-mono">nomi-26-4</span> or{' '}
                <span className="font-mono">arc-26-4</span>). It scopes every MCP query, source
                lookup, hook validation, and Knot check to a specific set of attached Vanilla,
                Maven, and Workspace sources. Clients pick a profile via{' '}
                <span className="font-mono text-emerald-300">/mcp?profile=&lt;slug&gt;</span> or the{' '}
                <span className="font-mono">X-MC-MCP-Profile</span> header.
              </p>
            </div>

            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">Three-Tier Deterministic Precedence</h3>
              <p className="text-zinc-400 leading-relaxed">
                When the same fully-qualified class name (FQCN) exists in multiple sources attached
                to a Profile, <span className="font-mono">mc-mcp</span> resolves strictly in order:
              </p>
              <ul className="mt-1.5 space-y-1 font-mono text-[11px] text-zinc-300">
                <li>
                  <span className="text-sky-300">100 · Workspace</span> — Live local edits synced by{' '}
                  <code>mc-mcp watch</code> (stored in PostgreSQL)
                </li>
                <li>
                  <span className="text-violet-300">50 · Maven</span> — Published library/mod JARs
                  from Reposilite or Maven repos
                </li>
                <li>
                  <span className="text-emerald-300">10 · Vanilla</span> — Unobfuscated Minecraft
                  26.x client bytecode + decompiled sources
                </li>
              </ul>
            </div>

            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">Sources &amp; Storage Layout</h3>
              <p className="text-zinc-400 leading-relaxed">
                Every indexed Minecraft version, Maven artifact, or synced module is stored as a{' '}
                <span className="text-zinc-200">Source</span>. PostgreSQL 18 stores symbol metadata,
                trigram/FTS search indexes, hooks, resources, and live workspace file contents,
                while large Vanilla and Maven JAR archives remain on the persistent{' '}
                <span className="font-mono">/data/cache</span> volume and are read by ZIP entry path
                on demand.
              </p>
            </div>
          </div>

          <div className="divide-y divide-zinc-800">
            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">
                Symbol Explorer &amp; Java 25 Bytecode Inspector
              </h3>
              <p className="text-zinc-400 leading-relaxed">
                Combines PostgreSQL <span className="font-mono">tsvector</span> +{' '}
                <span className="font-mono">pg_trgm</span> fuzzy ranking with exact JVM classfile
                inspection. Use the <span className="text-zinc-200">Source</span> tab to read
                syntax-highlighted Java and the <span className="text-zinc-200">Bytecode</span>{' '}
                tab to inspect exact JVM descriptors (e.g.{' '}
                <span className="font-mono text-emerald-300">tick()V</span>), access flags, Java 25
                record components, and inherited members.
              </p>
            </div>

            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">
                Hook Validator (Mixins, Access Wideners &amp; ATs)
              </h3>
              <p className="text-zinc-400 leading-relaxed">
                Parses <span className="font-mono">@Mixin</span>,{' '}
                <span className="font-mono">@Shadow</span>,{' '}
                <span className="font-mono">@Accessor</span>,{' '}
                <span className="font-mono">@Invoker</span>,{' '}
                <span className="font-mono">@Inject</span> /{' '}
                <span className="font-mono">@WrapOperation</span>, Fabric{' '}
                <span className="font-mono">.accesswidener</span> (v2 named), and NeoForge{' '}
                <span className="font-mono">accesstransformer.cfg</span> files and checks every
                target class, inherited member, and JVM descriptor against real compiled bytecode.
              </p>
            </div>

            <div className="p-4 space-y-1">
              <h3 className="font-semibold text-zinc-100">
                Knot Multi-Loader Parity &amp; Version Diff
              </h3>
              <p className="text-zinc-400 leading-relaxed">
                Maps <span className="font-mono">META-INF/services/*</span> interfaces from{' '}
                <span className="font-mono">common</span> to concrete{' '}
                <span className="font-mono">fabric</span> and{' '}
                <span className="font-mono">neoforge</span> implementations and flags missing
                loader bindings or broken config references. The{' '}
                <span className="font-mono">diff_versions</span> MCP tool compares two indexed
                versions (e.g., MC <span className="font-mono">26.3 → 26.4</span>) and lists
                affected workspace hooks &amp; imports.
              </p>
            </div>
          </div>
        </div>
      </section>

      {/* MCP Tools Reference */}
      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            Exposed MCP Tools (8 Tools · Stateless Streamable HTTP)
          </h2>
          <span className="font-mono text-[11px] text-zinc-500">
            Compatible with legacy &amp; modern MCP protocol eras
          </span>
        </div>
        <div className="border border-zinc-800 overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-zinc-900/80 text-zinc-400 text-left border-b border-zinc-800">
              <tr>
                <th className="py-2 px-3 font-medium">Tool</th>
                <th className="py-2 px-3 font-medium">Parameters</th>
                <th className="py-2 px-3 font-medium">Behavior</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70">
              {MCP_TOOLS.map((t) => (
                <tr key={t.name} className="hover:bg-zinc-900/40">
                  <td className="py-2 px-3 font-mono text-emerald-300 whitespace-nowrap align-top">
                    {t.name}
                  </td>
                  <td className="py-2 px-3 font-mono text-[11px] text-zinc-400 whitespace-nowrap align-top">
                    {t.params}
                  </td>
                  <td className="py-2 px-3 text-zinc-300 leading-relaxed">{t.description}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      {/* CLI & Security Reference */}
      <section className="grid grid-cols-1 md:grid-cols-2 border border-zinc-800 divide-y md:divide-y-0 md:divide-x divide-zinc-800 text-xs">
        <div className="p-4 space-y-2">
          <div className="flex items-center gap-1.5 font-semibold text-zinc-100">
            <Terminal className="w-3.5 h-3.5 text-emerald-400" />
            <span>Local Workspace Watcher CLI</span>
          </div>
          <p className="text-zinc-400">
            Run from your mod project root (auto-detects <span className="font-mono">common</span>,{' '}
            <span className="font-mono">fabric</span>, <span className="font-mono">neoforge</span>{' '}
            or reads <span className="font-mono">mc-mcp.toml</span>):
          </p>
          <pre className="p-2.5 bg-zinc-900 border border-zinc-800 font-mono text-[11px] text-emerald-300 overflow-x-auto">
{`mc-mcp watch \\
  --server ${origin} \\
  --token "$MC_MCP_TOKEN" \\
  --profile ${activeSlug} \\
  --dir .`}
          </pre>
        </div>

        <div className="p-4 space-y-2">
          <div className="font-semibold text-zinc-100">Security &amp; Token Scopes</div>
          <ul className="space-y-1.5 text-zinc-400 leading-relaxed">
            <li>
              <span className="font-mono text-zinc-200">mcp</span> — Grants access to{' '}
              <span className="font-mono">/mcp</span> tools (use this scope for IDE/AI clients).
            </li>
            <li>
              <span className="font-mono text-zinc-200">sync</span> — Grants access to{' '}
              <span className="font-mono">/api/workspaces/*</span> for{' '}
              <span className="font-mono">mc-mcp watch</span>.
            </li>
            <li>
              <span className="font-mono text-zinc-200">api</span> — Full Web UI &amp; management
              REST API access (repositories, indexing jobs, profiles, tokens).
            </li>
            <li>
              <span className="font-mono text-zinc-200">ALLOWED_HOSTS</span> — Strict{' '}
              <span className="font-mono">Host</span> &amp; <span className="font-mono">Origin</span>{' '}
              allowlist blocking DNS rebinding attacks.
            </li>
          </ul>
        </div>
      </section>
    </div>
  );
}
