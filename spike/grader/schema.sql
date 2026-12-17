-- What schedulers and runners have in common.

-- when the world was looked at for the list there is, and the next deadline
-- (the order may change then)
create table if not exists list (
  one  boolean primary key default true check (one),
  at   double precision not null,
  next double precision
);
insert into list (at) values (0) on conflict do nothing;

-- the list: a row per run wanted. The scheduler's columns, then the runners'
create table if not exists todo (
  name     text primary key,  -- REPO/STUDENT/COMMIT-OVERRIDE/TEST-IDS-IMAGEVERSION-N
  place    text not null,     -- whose it is: COURSE/PROJECT/MILESTONE
  batch    bigint not null,   -- how soon: those of a batch matter the same
  position int not null,
  image    text not null,
  cores    int not null,
  job      jsonb not null,    -- what else a runner needs to know

  available_at timestamptz not null default now(),  -- no one may take it before
  worker   text,              -- who's on it, if anyone
  tries    int not null default 0,
  why      text               -- why the last try that failed did
);

-- what's been run: the first result there is of a run is kept
create table if not exists results (
  name     text primary key,
  code     text not null,     -- REPO/STUDENT/COMMIT-OVERRIDE
  worker   text not null,
  finished timestamptz not null default now(),
  outcome  text not null,     -- pass, fail, timeout, unknown
  seconds  real not null,
  ran      jsonb not null     -- where, how, and what
);
create index if not exists results_code on results (code);

-- what a run left
create table if not exists files (
  name text references results on delete cascade,
  file text,
  data bytea not null,
  primary key (name, file)
);
