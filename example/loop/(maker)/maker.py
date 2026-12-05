# x is made from y, and y from x: a cycle
import makerfs


class Loop(makerfs.Maker):
    def label(self) -> str:
        return "loop"

    async def list(self) -> makerfs.Names:
        return ["x", "y"]

    async def produce(self, name: str) -> None:
        if name in ("x", "y"):
            other = "y" if name == "x" else "x"
            self.req.out(name).write_bytes(await self.req.read_bytes(other))
