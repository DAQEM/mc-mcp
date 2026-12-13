# mc-mcp

Self-hosted Minecraft MCP server with modded support.

## OIDC / Authentik Login

`mc-mcp` supports OpenID Connect (Authorization Code Flow with PKCE) for signing into the Web UI alongside API Bearer tokens for MCP agents and `mc-mcp watch`. All OIDC users are automatically granted admin access so you can manage profiles, sources, and create scoped API keys for agents.

### Authentik Setup

1. Create an **OAuth2/OpenID Provider** in Authentik:
   - **Client type**: Confidential (or Public with PKCE)
   - **Redirect URI**: `https://<your-mc-mcp-host>/api/auth/oidc/callback`
   - **Scopes**: `openid`, `email`, `profile`
   - **Signing Key**: Any RS256/ES256 key (or leave blank for HS256 with `OIDC_CLIENT_SECRET`)
   - *(Optional for avatar)*: Ensure your Authentik `profile` scope mapping includes `"picture": request.user.avatar` (or `"avatar": request.user.avatar`) so `mc-mcp` displays your Authentik profile picture.
2. Attach the provider to an Authentik **Application** and copy the **OpenID Configuration Issuer**, **Client ID**, and **Client Secret**.
3. Configure the environment variables (see [.env.example](.env.example)):

```env
ALLOWED_HOSTS=mc-mcp.example.com
PUBLIC_URL=https://mc-mcp.example.com
OIDC_ISSUER_URL=https://auth.example.com/application/o/mc-mcp/
OIDC_CLIENT_ID=your-client-id
OIDC_CLIENT_SECRET=your-client-secret
OIDC_PROVIDER_NAME=Authentik
```

`ADMIN_API_TOKEN` remains supported as an optional fallback or bootstrap token.

## Remote Compute Worker (Offload Indexing to Your PC)

If your VPS has limited RAM (e.g. 4 GB), you can disable local indexing on the VPS and run the heavy Vineflower decompilation and parsing on your PC:

1. On your VPS (`.env` / `docker-compose.yml`), set:
   ```env
   LOCAL_WORKERS=false
   ```
   Clicking **Load** or **Re-index** in the Web UI will queue jobs without running Vineflower on the VPS.
2. Create an API token with the `api` scope in **Settings → API & MCP Bearer Tokens** (or use `ADMIN_API_TOKEN`).
3. On your PC (with Java 25 JRE installed), run:
   ```bash
   mc-mcp worker \
     --server https://mc-mcp.example.com \
     --token mcmcp_... \
     --vineflower-xmx 8G
   ```
   Add `--once` to process all queued jobs and exit automatically.

The worker polls the VPS for queued Minecraft/Maven jobs, runs Vineflower and bytecode/AST indexing locally, streams live progress back to the Web UI (respecting Stop/Kill buttons), and uploads the finished JARs and indexed symbols to the VPS.

