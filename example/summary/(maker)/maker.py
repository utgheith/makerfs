# all the greetings in one file
import makerfs


class Summary(makerfs.Maker):
    def label(self) -> str:
        return "summary"

    async def list(self) -> makerfs.Names:
        return ["all.txt"]

    async def produce(self, name: str) -> None:
        if name == "all.txt":
            names = [n for n in await self.req.listdir("../greetings") if n != "(maker)"]
            text = b"".join([await self.req.read_bytes(f"../greetings/{n}") for n in names])
            self.req.out("all.txt").write_bytes(text)
