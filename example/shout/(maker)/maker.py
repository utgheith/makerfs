# each greeting, shouted: depends only on the greeting it shouts
import makerfs


class Shout(makerfs.Maker):
    def label(self) -> str:
        return "shout"

    async def list(self) -> makerfs.Names:
        return [n for n in await self.req.listdir("../greetings") if n != "(maker)"]

    async def produce(self, name: str) -> None:
        if await self.req.exists(f"../greetings/{name}"):
            # (ASCII only, as tr a-z A-Z)
            self.req.out(name).write_bytes((await self.req.read_bytes(f"../greetings/{name}")).upper())
