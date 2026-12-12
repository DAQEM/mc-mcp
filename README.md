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
