-- 0002_seed_personal.sql
-- Idempotent seed data for the default Personal user, built-in exercises, and DAY A split.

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
    insert into public.plan_days (plan_id, name, day_order, focus_subtitle)
    values (v_plan_id, 'DAY A', 1, 'Squat · Incline · Pulldown · Shoulders & Arms')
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
