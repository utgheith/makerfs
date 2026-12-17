# status.py: how things are: the list, who's on what, what couldn't be run,
# and how many threads' worth of work there is (what to start or stop
# runners by).
import time

from db import Database

with Database("status")() as c:

    def rows(sql: str) -> list[dict]:
        return c.execute(sql).fetchall()

    [head] = rows(
        "select extract(epoch from now())::float8 - at as age, next, (select count(*) from todo) as n from list"
    )
    print(f"the list is {head['age']:.0f}s old: {head['n']} runs to make")
    if head["next"]:
        print(f"the next deadline is {time.strftime('%F %T', time.localtime(head['next']))}")
    [runners] = (
        rows("""select count(*) as n, (select count(*) from todo where worker is not null and available_at > now())
                        as busy from pg_stat_activity where application_name = 'runner'""")
    )
    print(f"{runners['n']} runners, {runners['busy']} runs being made")
    for r in rows("""select image, count(*) as n, sum(cores) as threads from todo
                     where available_at <= now() group by image order by image"""):
        print(f"free to take: {r['n']} of {r['image']}, {r['threads']} threads if all at once")
    for r in rows("select place, count(*) as n from todo group by place order by min(batch)"):
        print(f"  {r['n']:5} {r['place']}")
    for r in rows("select name, tries, why from todo where why is not null order by batch, position"):
        print(f"tried {r['tries']} times: {r['name']}: {r['why']}")
