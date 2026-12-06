-- 0004_oauth.sql
-- OAuth 2.1 Authorization Server tables for remote MCP clients (e.g. Gemini).
-- Supports Dynamic Client Registration (RFC 7591), PKCE S256 authorization codes,
-- and rotating refresh tokens. Issued access tokens are stored hashed in public.api_tokens.

create table if not exists public.oauth_clients (
  client_id                  text primary key,
  client_secret_hash         text,
  client_name                text not null,
  redirect_uris              text[] not null,
  grant_types                text[] not null default array['authorization_code', 'refresh_token']::text[],
  response_types             text[] not null default array['code']::text[],
  token_endpoint_auth_method text not null default 'none',
  scope                      text not null default 'mcp',
  created_at                 timestamptz not null default now()
);

create table if not exists public.oauth_authorization_codes (
  code_hash             text primary key,
  client_id             text not null references public.oauth_clients(client_id) on delete cascade,
  user_id               uuid not null references public.users(id) on delete cascade,
  redirect_uri          text not null,
  code_challenge        text not null,
  code_challenge_method text not null,
  scope                 text not null,
  resource              text,
  expires_at            timestamptz not null,
  used_at               timestamptz,
  created_at            timestamptz not null default now()
);

create index if not exists idx_oauth_auth_codes_expires_at
  on public.oauth_authorization_codes (expires_at);

create table if not exists public.oauth_refresh_tokens (
  token_hash  text primary key,
  client_id   text not null references public.oauth_clients(client_id) on delete cascade,
  user_id     uuid not null references public.users(id) on delete cascade,
  scope       text not null,
  expires_at  timestamptz not null,
  revoked_at  timestamptz,
  created_at  timestamptz not null default now()
);

create index if not exists idx_oauth_refresh_tokens_user_active
  on public.oauth_refresh_tokens (user_id)
  where revoked_at is null;
