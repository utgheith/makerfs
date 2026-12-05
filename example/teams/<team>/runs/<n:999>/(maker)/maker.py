# teams/<team>/runs/<n:999>/: a run of a team, $n. Its maker has a file named
# mkdir: there are only the runs people make (mkdir), and rmdir removes one.
#
#   outcome   pass, if the team has two members or more, else fail: the
#             maker happy, or sad, as mtop counts them. It takes half a
#             second, described as it's made ("run red#0"), for mtop.
import asyncio

import makerfs
from makerfs import MountPath


class Run(makerfs.Maker):
    def __init__(self, req: makerfs.Request, team: MountPath | None = None, n: MountPath | None = None,
                 **_: MountPath | None) -> None:
        super().__init__(req)
        self.team, self.n = team, n

    def label(self) -> str:
        return f"run {self.team.name if self.team else '*'}/{self.n.name if self.n else '*'}"

    async def list(self) -> makerfs.Names:
        return ["outcome"]

    async def produce(self, name: str) -> None:
        assert self.team is not None and self.n is not None
        self.req.describe(f"run {self.team.name}#{self.n.name}")
        members = (await self.req.read_text("../../members.txt")).split()
        await asyncio.sleep(0.5)
        if len(members) >= 2:
            self.req.happy()
            self.req.out(name).write_text("pass\n")
        else:
            self.req.sad("too few members")
            self.req.out(name).write_text("fail\n")
