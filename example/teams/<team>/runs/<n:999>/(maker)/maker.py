# teams/<team>/runs/<n:999>/: a run of a team, $n. Its maker has a file named
# mkdir: there are only the runs people make (mkdir), and rmdir removes one.
# A Directory: what it makes is its entries, each the type it returns.
#
#   outcome   pass, if the team has two members or more, else fail: the
#             maker happy, or sad, as mtop counts them. It takes half a
#             second, described as it's made ("run red#0"), for mtop.
import asyncio

import makerfs
from makerfs import MountPath, entry


class Run(makerfs.Directory):
    team: MountPath
    n: MountPath

    def label(self) -> str:
        # (n isn't set when it's asked for names(), a level up)
        return f"run {self.team.name}/{self.n.name if hasattr(self, 'n') else '*'}"

    @entry
    async def outcome(self) -> str:
        self.req.describe(f"run {self.team.name}#{self.n.name}")
        members = (await self.req.read_text("../../members.txt")).split()
        await asyncio.sleep(0.5)
        if len(members) >= 2:
            self.req.happy()
            return "pass\n"
        self.req.sad("too few members")
        return "fail\n"
