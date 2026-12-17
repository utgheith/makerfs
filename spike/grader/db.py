# The database, which is all that schedulers and runners share (schema.sql):
# which one is said by libpq's variables (PGHOST, PGUSER, PGPASSWORD, ...).
# The only clock that counts is its own.
#
#   python db.py    makes the tables, if they aren't there
import os
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

import psycopg
from psycopg.rows import dict_row
from psycopg.types.json import Jsonb

# (it can't be reached, or went away: to be tried again)
Unreachable = (psycopg.OperationalError, psycopg.InterfaceError)

# (a run not renewed for this long is nobody's: s)
LEASE = float(os.environ.get("RUNNER_LEASE", 60))
# (the wait after a try that failed)
AGAIN = float(os.environ.get("RUNNER_AGAIN", 10))
# (each is doubled each time, up to a most: what's wrong may be a machine,
# so a run's never given up on; nor may one that kills its runners have
# them all)
MOST = 600


def wait(first: float, tries: str) -> str:
    return f"least({first} * 2 ^ least({tries}, 20), {max(MOST, first)}) * interval '1 s'"


# (what a runner could take now)
FREE = "available_at <= now() and image = any(%(images)s) and cores <= %(threads)s"
FIRST = "order by batch, job->>'code' <> %(code)s, position limit 1"


class Database:
    """a connection, made when it's needed, and again once it's lost"""

    def __init__(self, who: str) -> None:
        self.who = who
        self.connection: psycopg.Connection | None = None

    @contextmanager
    def __call__(self) -> Iterator[psycopg.Cursor]:
        """a transaction"""
        try:
            if self.connection is None:
                self.connection = psycopg.connect(
                    application_name=self.who, autocommit=True, connect_timeout=10, tcp_user_timeout=30_000,
                    options="-c idle_in_transaction_session_timeout=30s", row_factory=dict_row,
                )  # fmt: skip
            with self.connection.transaction(), self.connection.cursor() as c:
                yield c
        except BaseException:
            self.close()
            raise

    def close(self) -> None:
        if self.connection is not None:
            self.connection.close()
            self.connection = None


# ---- a runner's side: `me` is its name


def look(db: Database, images: list[str], threads: int, code: str) -> dict | None:
    """what there is to run first: of what matters the same, what's of
    `code`"""
    with db() as c:
        c.execute(f"select * from todo where {FREE} {FIRST}", {"images": images, "threads": threads, "code": code})
        return c.fetchone()


def take(db: Database, me: str, images: list[str], cores: int, code: str) -> dict | None:
    """the same, of those for `cores`, and now it's this runner's"""
    with db() as c:
        c.execute(
            f"""update todo set worker = %(me)s, tries = tries + 1, available_at = now() + {wait(LEASE, "tries")}
                where name = (select name from todo where {FREE} and cores = %(threads)s {FIRST}
                              for update skip locked)
                returning *""",
            {"me": me, "images": images, "threads": cores, "code": code},
        )
        return c.fetchone()


def renew(db: Database, me: str, name: str) -> bool:
    """false if it isn't this runner's any more: another's, done, or no
    longer wanted"""
    with db() as c:
        c.execute(
            f"update todo set available_at = now() + {wait(LEASE, 'tries - 1')} where name = %s and worker = %s",
            (name, me),
        )
        return c.rowcount == 1


def give_back(db: Database, me: str, name: str) -> None:
    """as if it hadn't been taken"""
    with db() as c:
        c.execute(
            "update todo set worker = null, tries = tries - 1, available_at = now() where name = %s and worker = %s",
            (name, me),
        )


def failed(db: Database, me: str, name: str, why: str) -> bool:
    """it couldn't be run (false: nor is it this runner's any more)"""
    with db() as c:
        c.execute(
            f"""update todo set worker = null, why = %s, available_at = now() + {wait(AGAIN, "tries - 1")}
                where name = %s and worker = %s""",
            (f"{me}: {why}".replace("\0", ""), name, me),
        )
        return c.rowcount == 1


def finish(db: Database, me: str, job: dict, outcome: str, seconds: float, ran: dict, files: dict[str, bytes]) -> bool:
    """its result, and it's off the list: false if there was one already"""
    with db() as c:
        c.execute(
            """insert into results (name, code, worker, outcome, seconds, ran) values (%s, %s, %s, %s, %s, %s)
               on conflict do nothing""",
            (job["name"], job["job"]["code"], me, outcome, seconds, Jsonb(ran)),
        )
        first = c.rowcount == 1
        if first:
            c.executemany(
                "insert into files values (%s, %s, %b)", [(job["name"], file, data) for file, data in files.items()]
            )
        c.execute("delete from todo where name = %s", (job["name"],))
        return first


# ---- a scheduler's


def replace(
    db: Database, at: float, following: float | None, entries: list[dict], wrong: list[str]
) -> list[dict] | None:
    """the list is now `entries`, the world as it was `at`; what's of a place
    that starts as one of `wrong` (it couldn't be read) stays. Who's on what
    is left alone, but what's no longer wanted goes, whoever's on it. The
    jobs there were; None if there's a newer list"""
    with db() as c:
        # (its row is locked: one at a time)
        c.execute("update list set at = %s, next = %s where at < %s", (at, following, at))
        if not c.rowcount:
            return None
        before = c.execute("select job from todo").fetchall()
        c.execute("create temp table new (like todo including defaults) on commit drop")
        with c.copy("copy new (name, place, batch, position, image, cores, job) from stdin") as rows:
            for i, e in enumerate(entries):
                rows.write_row((e["name"], e["place"], e["batch"], i, e["image"], e["cores"], Jsonb(e["job"])))
        c.execute("delete from todo t where not exists (select from new where new.name = t.name)"
                  " and not exists (select from unnest(%s::text[]) w where starts_with(t.place, w))", (wrong,))  # fmt: skip
        last = entries[-1]["batch"] + 1 if entries else 0
        c.execute("update todo t set batch = %s where not exists (select from new where new.name = t.name)", (last,))
        c.execute(
            """insert into todo select * from new on conflict (name) do update set
               (place, batch, position, image, cores, job) =
               (excluded.place, excluded.batch, excluded.position, excluded.image, excluded.cores, excluded.job)"""
        )
        # (what was done since the results were looked at)
        c.execute("delete from todo using results where todo.name = results.name")
        return [r["job"] for r in before]


if __name__ == "__main__":
    with Database("setup")() as c:
        c.execute((Path(__file__).parent / "schema.sql").read_text())
