# teams/<team>/: a team, $team, one per line of ../inputs/teams.txt (its
# name, then its members). A template: one directory per instance, each as
# the template is (its runs/ too).
#
#   names        (in teams/) each line's first word
#   members.txt  the rest of its line, sorted, a line each (by sort, a
#                program run: its production's log has the command line)
#   first@       a link to its first run, runs/000 (made or not)
import makerfs
from makerfs import MountPath


class Team(makerfs.Maker):
    def __init__(self, req: makerfs.Request, team: MountPath | None = None, **_: MountPath | None) -> None:
        super().__init__(req)
        self.team = team

    def label(self) -> str:
        return f"team {self.team.name if self.team else '*'}"

    @classmethod
    def version(cls) -> int:
        # (raised when what it makes changes: see makerfs.Maker.version)
        return 1

    async def names(self) -> makerfs.Names:
        return [line.split()[0] for line in (await self.req.read_text("../inputs/teams.txt")).splitlines() if line.strip()]

    async def list(self) -> makerfs.Names:
        return ["members.txt", "first@"]

    async def produce(self, name: str) -> None:
        assert self.team is not None
        match name:
            case "members.txt":
                lines = (await self.req.read_text("../../inputs/teams.txt")).splitlines()
                members = next(line.split()[1:] for line in lines if line.split()[:1] == [self.team.name])
                given = self.req.scratch() / "given"
                given.write_text("".join(f"{m}\n" for m in members))
                r = await self.req.run(["sort", given], cwd=self.req.scratch(), say=True)
                self.req.out(name).write_bytes(r.stdout)
            case "first":
                self.req.out(name).symlink_to("runs/000")
