-- 0005_identities.sql
-- Multi-user external identity mapping (Sign in with Apple, Google OIDC)
-- and one-time server-side OIDC login states for web /oauth/authorize & iOS ASWebAuthenticationSession.

create table if not exists public.user_identities (
  provider   text not null,
  subject    text not null,
  user_id    uuid not null references public.users(id) on delete cascade,
  email      text,
  created_at timestamptz not null default now(),
  primary key (provider, subject)
);

create index if not exists idx_user_identities_user_id
  on public.user_identities (user_id);

create table if not exists public.oidc_login_states (
  state_hash   text primary key,
  provider     text not null,
  nonce        text not null,
  flow         text not null,
  payload_json jsonb not null,
  expires_at   timestamptz not null,
  used_at      timestamptz,
  created_at   timestamptz not null default now()
);

create index if not exists idx_oidc_login_states_expires_at
  on public.oidc_login_states (expires_at);
