# takes a second: readers that come meanwhile share the production
import asyncio

import makerfs


class Slow(makerfs.Maker):
    def label(self) -> str:
        return "slow"

    async def list(self) -> makerfs.Names:
        return ["it.txt"]

    async def produce(self, name: str) -> None:
        if name == "it.txt":
            self.req.say("taking a second")
            await asyncio.sleep(1)
            self.req.out("it.txt").write_text("done\n")
