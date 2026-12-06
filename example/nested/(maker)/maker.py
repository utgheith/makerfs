# makes a directory with a maker of its own
import makerfs

INNER = """import makerfs


class Inner(makerfs.Maker):
    async def list(self) -> makerfs.Names:
        return ["leaf.txt"]

    async def produce(self, name: str) -> None:
        if name == "leaf.txt":
            self.req.out("leaf.txt").write_text("leaf from the inner maker\\n")
"""


class Nested(makerfs.Maker):
    def label(self) -> str:
        return "nested"

    async def list(self) -> makerfs.Names:
        return ["sub/"]

    async def produce(self, name: str) -> None:
        if name == "sub":
            d = self.req.out("sub", "(maker)")
            d.mkdir(parents=True)
            (d / "maker.py").write_text(INNER)
