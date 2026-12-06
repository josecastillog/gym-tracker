-- Personal Gym Tracker — Portable, Multi-User-Ready PostgreSQL Schema
-- Compatible with Neon, Supabase, and Azure Database for PostgreSQL.
--
-- Hierarchy:
--   users -> workout_plans -> plan_days -> plan_day_exercises -> exercises
--   users -> workout_sessions (optionally linked to plan_days) -> set_entries

create extension if not exists pgcrypto;

-- ---------------------------------------------------------------------------
-- 1. Users (Single-user default today; multi-user ready later)
-- ---------------------------------------------------------------------------

create table if not exists public.users (
  id           uuid primary key default gen_random_uuid(),
  display_name text not null,
  email        text unique,
  created_at   timestamptz not null default now(),
  updated_at   timestamptz not null default now()
);

-- ---------------------------------------------------------------------------
-- 2. Planning & Templates (Plan -> Day N -> Prescribed Exercises)
-- ---------------------------------------------------------------------------

create table if not exists public.workout_plans (
  id          uuid primary key default gen_random_uuid(),
  user_id     uuid not null references public.users(id) on delete cascade,
  name        text not null,
  description text,
  is_active   boolean not null default true,
  created_at  timestamptz not null default now(),
  updated_at  timestamptz not null default now()
);

create table if not exists public.plan_days (
  id          uuid primary key default gen_random_uuid(),
  plan_id     uuid not null references public.workout_plans(id) on delete cascade,
  name        text not null,           -- e.g. 'DAY A', 'DAY B'
  day_order   integer not null check (day_order > 0),
  notes       text,
  created_at  timestamptz not null default now(),
  updated_at  timestamptz not null default now(),
  unique (plan_id, day_order)
);

-- owner_user_id is NULL for shared/built-in exercises, non-null for user-created ones.
create table if not exists public.exercises (
  id             uuid primary key default gen_random_uuid(),
  owner_user_id  uuid references public.users(id) on delete cascade,
  name           text not null,
  muscle_group   text not null,        -- e.g. 'Legs', 'Chest', 'Back', 'Shoulders', 'Arms'
  equipment      text,                 -- e.g. 'Barbell', 'Machine', 'Cable', 'Dumbbell'
  default_unit   text not null default 'lb' check (default_unit in ('lb', 'kg')),
  notes          text,
  created_at     timestamptz not null default now()
);

create unique index if not exists uq_exercises_global_name
  on public.exercises (lower(name))
  where owner_user_id is null;

create unique index if not exists uq_exercises_user_name
  on public.exercises (owner_user_id, lower(name))
  where owner_user_id is not null;

create table if not exists public.plan_day_exercises (
  id              uuid primary key default gen_random_uuid(),
  plan_day_id     uuid not null references public.plan_days(id) on delete cascade,
  exercise_id     uuid not null references public.exercises(id) on delete restrict,
  sort_order      integer not null check (sort_order > 0),
  target_sets     integer not null check (target_sets > 0),
  target_rep_min  integer not null check (target_rep_min > 0),
  target_rep_max  integer not null check (target_rep_max >= target_rep_min),
  target_rir      numeric(3,1) check (target_rir >= 0 and target_rir <= 10),
  notes           text,
  created_at      timestamptz not null default now(),
  unique (plan_day_id, sort_order)
);

-- ---------------------------------------------------------------------------
-- 3. Workout Tracking (Sessions -> Set Entries)
-- ---------------------------------------------------------------------------

create table if not exists public.workout_sessions (
  id             uuid primary key default gen_random_uuid(),
  user_id        uuid not null references public.users(id) on delete cascade,
  plan_day_id    uuid references public.plan_days(id) on delete set null,
  title          text not null,        -- Snapshot of day name (e.g. 'DAY A')
  started_at     timestamptz not null default now(),
  completed_at   timestamptz,
  bodyweight     numeric(6,2) check (bodyweight > 0),
  bodyweight_unit text not null default 'lb' check (bodyweight_unit in ('lb', 'kg')),
  notes          text,
  created_at     timestamptz not null default now(),
  updated_at     timestamptz not null default now()
);

create table if not exists public.set_entries (
  id                    uuid primary key default gen_random_uuid(),
  session_id            uuid not null references public.workout_sessions(id) on delete cascade,
  exercise_id           uuid not null references public.exercises(id) on delete restrict,
  plan_day_exercise_id  uuid references public.plan_day_exercises(id) on delete set null,
  set_number            integer not null check (set_number > 0),
  weight                numeric(7,2) not null default 0 check (weight >= 0),
  unit                  text not null default 'lb' check (unit in ('lb', 'kg')),
  reps                  integer not null check (reps >= 0),
  rir                   numeric(3,1) check (rir >= 0 and rir <= 10),
  is_warmup             boolean not null default false,
  notes                 text,
  logged_at             timestamptz not null default now()
);

-- ---------------------------------------------------------------------------
-- 4. Indexes
-- ---------------------------------------------------------------------------

create index if not exists idx_workout_plans_user_active
  on public.workout_plans (user_id, is_active);

create index if not exists idx_plan_days_plan_id
  on public.plan_days (plan_id, day_order);

create index if not exists idx_plan_day_exercises_day_id
  on public.plan_day_exercises (plan_day_id, sort_order);

create index if not exists idx_workout_sessions_user_started
  on public.workout_sessions (user_id, started_at desc);

create index if not exists idx_workout_sessions_plan_day_id
  on public.workout_sessions (plan_day_id, started_at desc);

create index if not exists idx_set_entries_session_id
  on public.set_entries (session_id, exercise_id, set_number);

create index if not exists idx_set_entries_exercise_logged
  on public.set_entries (exercise_id, logged_at desc);

-- ---------------------------------------------------------------------------
-- 5. Updated-at Triggers
-- ---------------------------------------------------------------------------

create or replace function public.set_updated_at()
returns trigger
language plpgsql
as $$
begin
  new.updated_at = now();
  return new;
end;
$$;

drop trigger if exists trg_users_updated_at on public.users;
create trigger trg_users_updated_at
  before update on public.users
  for each row execute function public.set_updated_at();

drop trigger if exists trg_workout_plans_updated_at on public.workout_plans;
create trigger trg_workout_plans_updated_at
  before update on public.workout_plans
  for each row execute function public.set_updated_at();

drop trigger if exists trg_plan_days_updated_at on public.plan_days;
create trigger trg_plan_days_updated_at
  before update on public.plan_days
  for each row execute function public.set_updated_at();

drop trigger if exists trg_workout_sessions_updated_at on public.workout_sessions;
create trigger trg_workout_sessions_updated_at
  before update on public.workout_sessions
  for each row execute function public.set_updated_at();

-- ---------------------------------------------------------------------------
-- 6. Seed Data: Personal User + Built-in Exercises + DAY A Plan
-- ---------------------------------------------------------------------------

insert into public.users (id, display_name)
values ('00000000-0000-0000-0000-000000000001', 'Personal')
on conflict (id) do nothing;

insert into public.exercises (owner_user_id, name, muscle_group, equipment, default_unit) values
  (null, 'Barbell Squat',               'Legs',      'Barbell',  'lb'),
  (null, 'Incline Chest Press Machine', 'Chest',     'Machine',  'lb'),
  (null, 'Lat Pulldown',                'Back',      'Cable',    'lb'),
  (null, 'Seated Leg Curl',             'Legs',      'Machine',  'lb'),
  (null, 'Machine Lateral Raise',       'Shoulders', 'Machine',  'lb'),
  (null, 'Face Pull',                   'Shoulders', 'Cable',    'lb'),
  (null, 'Rope Pushdown',               'Arms',      'Cable',    'lb'),
  (null, 'Standing DB Curl',            'Arms',      'Dumbbell', 'lb')
on conflict do nothing;

do $$
declare
  v_user_id  uuid := '00000000-0000-0000-0000-000000000001';
  v_plan_id  uuid;
  v_day_a_id uuid;
begin
  select id into v_plan_id
  from public.workout_plans
  where user_id = v_user_id and name = 'Full Body Split'
  limit 1;

  if v_plan_id is null then
    insert into public.workout_plans (user_id, name, description, is_active)
    values (v_user_id, 'Full Body Split', 'Personal hypertrophy & strength split', true)
    returning id into v_plan_id;
  end if;

  select id into v_day_a_id
  from public.plan_days
  where plan_id = v_plan_id and name = 'DAY A'
  limit 1;

  if v_day_a_id is null then
    insert into public.plan_days (plan_id, name, day_order)
    values (v_plan_id, 'DAY A', 1)
    returning id into v_day_a_id;
  end if;

  insert into public.plan_day_exercises
    (plan_day_id, exercise_id, sort_order, target_sets, target_rep_min, target_rep_max)
  select
    v_day_a_id,
    e.id,
    v.sort_order,
    v.target_sets,
    v.target_rep_min,
    v.target_rep_max
  from (values
    ('Barbell Squat',               1, 4,  6, 10),
    ('Incline Chest Press Machine', 2, 4,  8, 12),
    ('Lat Pulldown',                3, 4,  8, 12),
    ('Seated Leg Curl',             4, 3, 10, 15),
    ('Machine Lateral Raise',       5, 4, 12, 20),
    ('Face Pull',                   6, 2, 15, 20),
    ('Rope Pushdown',               7, 3, 10, 15),
    ('Standing DB Curl',            8, 3, 10, 15)
  ) as v(name, sort_order, target_sets, target_rep_min, target_rep_max)
  join public.exercises e
    on e.owner_user_id is null and lower(e.name) = lower(v.name)
  on conflict (plan_day_id, sort_order) do nothing;
end;
$$;
