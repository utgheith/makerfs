# a greeting per name in ../inputs/names.txt
import makerfs


class Greetings(makerfs.Maker):
    def label(self) -> str:
        return "greetings"

    async def names_txt(self) -> list[str]:
        return [n for n in (await self.req.read_text("../inputs/names.txt")).splitlines() if n]

    async def list(self) -> makerfs.Names:
        return [f"{n}.txt" for n in await self.names_txt()]

    async def produce(self, file: str) -> None:
        if file.endswith(".txt") and file[:-4] in await self.names_txt():
            greeting = (await self.req.read_text("../inputs/greeting.txt")).rstrip("\n")
            self.req.out(file).write_text(f"{greeting}, {file[:-4]}\n")
