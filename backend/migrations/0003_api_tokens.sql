-- 0003_api_tokens.sql
-- Scoped, revocable Personal Access Tokens (SHA-256 hashed at rest).
-- Supports separate iOS and MCP tokens in Phase 1 and user-managed MCP tokens in Phase 2.

create table if not exists public.api_tokens (
  id           uuid primary key default gen_random_uuid(),
  user_id      uuid not null references public.users(id) on delete cascade,
  name         text not null,
  token_hash   text not null unique,   -- Lowercase hex SHA-256 of raw bearer token
  scopes       text[] not null default array['api']::text[],
  last_used_at timestamptz,
  expires_at   timestamptz,
  revoked_at   timestamptz,
  created_at   timestamptz not null default now(),
  unique (user_id, name)
);

create index if not exists idx_api_tokens_user_active
  on public.api_tokens (user_id)
  where revoked_at is null;
