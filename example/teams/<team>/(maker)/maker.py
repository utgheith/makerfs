# teams/<team>/: a team, $team, one per line of ../inputs/teams.txt (its
# name, then its members). A template: one directory per instance, each as
# the template is (its runs/ too). A Directory: what it makes is its entries, each the type it returns.
#
#   names        (in teams/) each line's first word
#   members.txt  the rest of its line, sorted, a line each (by sort, a
#                program run: its production's log has the command line)
#   first@       a link to its first run, runs/000 (made or not)
import makerfs
from makerfs import Link, MountPath, entry


class Team(makerfs.Directory):
    team: MountPath

    def label(self) -> str:
        return f"team {self.team.name if hasattr(self, 'team') else '*'}"

    @classmethod
    def version(cls) -> int:
        # (raised when what it makes changes: see makerfs.Maker.version)
        return 1

    async def names(self) -> makerfs.Names:
        return [
            line.split()[0] for line in (await self.req.read_text("../inputs/teams.txt")).splitlines() if line.strip()
        ]

    @entry("members.txt")
    async def members(self) -> bytes:
        lines = (await self.req.read_text("../../inputs/teams.txt")).splitlines()
        members = next(line.split()[1:] for line in lines if line.split()[:1] == [self.team.name])
        given = self.req.scratch() / "given"
        given.write_text("".join(f"{m}\n" for m in members))
        r = await self.req.run(["sort", given], cwd=self.req.scratch(), say=True)
        return r.stdout

    @entry
    def first(self) -> Link:
        return Link("runs/000")
