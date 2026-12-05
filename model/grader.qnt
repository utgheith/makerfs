module grader {
  pure val SOURCES: Set[str] = Set("commit/alice", "commit/bob", "iterations", "test/bob", "test/t1")

  pure val PRODUCTS: Set[str] = Set("report/alice", "report/bob", "run/alice/bob/0", "run/alice/bob/1", "run/alice/t1/0", "run/alice/t1/1", "run/bob/bob/0", "run/bob/bob/1", "run/bob/t1/0", "run/bob/t1/1")

  pure val ORDER: List[str] = ["run/alice/t1/0", "run/alice/t1/1", "run/alice/bob/0", "run/alice/bob/1", "run/bob/t1/0", "run/bob/t1/1", "run/bob/bob/0", "run/bob/bob/1", "report/alice", "report/bob"]

  pure val DEMAND_ORDER: List[str] = ["report/bob", "report/alice", "run/bob/bob/1", "run/bob/bob/0", "run/bob/t1/1", "run/bob/t1/0", "run/alice/bob/1", "run/alice/bob/0", "run/alice/t1/1", "run/alice/t1/0"]

  pure val MAX: str -> int = Map("commit/alice" -> 1, "commit/bob" -> 1, "iterations" -> 1, "test/bob" -> 2, "test/t1" -> 1)

  pure val ROOTS: Set[str] = Set("report/alice", "report/bob")

  pure val EFFECTS: str -> Set[str] = Map("commit/alice" -> Set("report/alice", "run/alice/bob/0", "run/alice/bob/1", "run/alice/t1/0", "run/alice/t1/1"), "commit/bob" -> Set("report/bob", "run/bob/bob/0", "run/bob/bob/1", "run/bob/t1/0", "run/bob/t1/1"), "iterations" -> Set("report/alice", "report/bob", "run/alice/bob/1", "run/alice/t1/1", "run/bob/bob/1", "run/bob/t1/1"), "test/bob" -> Set("report/alice", "report/bob", "run/alice/bob/0", "run/alice/bob/1", "run/bob/bob/0", "run/bob/bob/1"), "test/t1" -> Set("report/alice", "report/bob", "run/alice/t1/0", "run/alice/t1/1", "run/bob/t1/0", "run/bob/t1/1"))

  var version: str -> int

  var content: str -> Set[(str, int)]

  var reads: str -> (str -> int)

  var made: Set[str]

  var seen: str -> (str -> Set[(str, int)])

  var wasted: bool

  var lastChange: str

  var clean: bool

  var since: Set[str]

  val depsNow = PRODUCTS.mapBy(x1 => (if ((x1 == "run/alice/t1/0")) Set("commit/alice", "test/t1") else (if ((x1 == "run/alice/t1/1")) Set("commit/alice", "test/t1") else (if ((x1 == "run/alice/bob/0")) Set("commit/alice", "test/bob") else (if ((x1 == "run/alice/bob/1")) Set("commit/alice", "test/bob") else (if ((x1 == "run/bob/t1/0")) Set("commit/bob", "test/t1") else (if ((x1 == "run/bob/t1/1")) Set("commit/bob", "test/t1") else (if ((x1 == "run/bob/bob/0")) Set("commit/bob", "test/bob") else (if ((x1 == "run/bob/bob/1")) Set("commit/bob", "test/bob") else (if ((x1 == "report/alice")) Set("iterations", "test/bob").union((if ((true and true)) Set("run/alice/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/alice/t1/1") else Set())).union((if ((content.get("test/bob").exists(x2 => (x2._2 >= 1)) and true)) Set("run/alice/bob/0") else Set())).union((if ((content.get("test/bob").exists(x2 => (x2._2 >= 1)) and content.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/alice/bob/1") else Set())) else Set("iterations", "test/bob").union((if ((true and true)) Set("run/bob/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/bob/t1/1") else Set())).union((if ((content.get("test/bob").exists(x2 => (x2._2 >= 1)) and true)) Set("run/bob/bob/0") else Set())).union((if ((content.get("test/bob").exists(x2 => (x2._2 >= 1)) and content.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/bob/bob/1") else Set()))))))))))))

  val truth = ORDER.foldl(SOURCES.mapBy(x1 => content.get(x1)), (a1, x1) => a1.put(x1, (if ((x1 == "run/alice/t1/0")) Set("commit/alice", "test/t1").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/alice/t1/1")) Set("commit/alice", "test/t1").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/alice/bob/0")) Set("commit/alice", "test/bob").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/alice/bob/1")) Set("commit/alice", "test/bob").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/bob/t1/0")) Set("commit/bob", "test/t1").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/bob/t1/1")) Set("commit/bob", "test/t1").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/bob/bob/0")) Set("commit/bob", "test/bob").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "run/bob/bob/1")) Set("commit/bob", "test/bob").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "report/alice")) Set("iterations", "test/bob").union((if ((true and true)) Set("run/alice/t1/0") else Set())).union((if ((true and a1.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/alice/t1/1") else Set())).union((if ((a1.get("test/bob").exists(x2 => (x2._2 >= 1)) and true)) Set("run/alice/bob/0") else Set())).union((if ((a1.get("test/bob").exists(x2 => (x2._2 >= 1)) and a1.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/alice/bob/1") else Set())).map(x2 => a1.get(x2)).flatten() else Set("iterations", "test/bob").union((if ((true and true)) Set("run/bob/t1/0") else Set())).union((if ((true and a1.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/bob/t1/1") else Set())).union((if ((a1.get("test/bob").exists(x2 => (x2._2 >= 1)) and true)) Set("run/bob/bob/0") else Set())).union((if ((a1.get("test/bob").exists(x2 => (x2._2 >= 1)) and a1.get("iterations").exists(x2 => (x2._2 >= 1)))) Set("run/bob/bob/1") else Set())).map(x2 => a1.get(x2)).flatten())))))))))))

  val fresh = ORDER.foldl(SOURCES.mapBy(x1 => true), (a1, x1) => a1.put(x1, (made.contains(x1) and reads.get(x1).keys().forall(x2 => (if (reads.get(x1).keys().contains(x2)) ((reads.get(x1).get(x2) == version.get(x2)) and a1.get(x2)) else false)))))

  val needed = DEMAND_ORDER.foldl(Map(), (a1, x1) => a1.put(x1, (ROOTS.contains(x1) or a1.keys().exists(x2 => (a1.get(x2) and depsNow.get(x2).contains(x1))))))

  action change(src: str): bool = all {
    ((version.get(src) < MAX.get(src)) and PRODUCTS.forall(x1 => (needed.get(x1) implies fresh.get(x1)))),
    version' = version.set(src, (version.get(src) + 1)),
    content' = content.set(src, Set((src, (version.get(src) + 1)))),
    wasted' = false,
    lastChange' = src,
    clean' = PRODUCTS.forall(x1 => (needed.get(x1) implies fresh.get(x1))),
    since' = Set(),
    reads' = reads,
    made' = made,
    seen' = seen,
  }

  action produce(p: str): bool = all {
    ((needed.get(p) and not(fresh.get(p))) and depsNow.get(p).forall(x1 => fresh.get(x1))),
    content' = content.set(p, (if ((p == "run/alice/t1/0")) Set("commit/alice", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/t1/1")) Set("commit/alice", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/bob/0")) Set("commit/alice", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/bob/1")) Set("commit/alice", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/t1/0")) Set("commit/bob", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/t1/1")) Set("commit/bob", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/bob/0")) Set("commit/bob", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/bob/1")) Set("commit/bob", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "report/alice")) Set("iterations", "test/bob").union((if ((true and true)) Set("run/alice/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/alice/t1/1") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and true)) Set("run/alice/bob/0") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/alice/bob/1") else Set())).map(x1 => content.get(x1)).flatten() else Set("iterations", "test/bob").union((if ((true and true)) Set("run/bob/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/bob/t1/1") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and true)) Set("run/bob/bob/0") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/bob/bob/1") else Set())).map(x1 => content.get(x1)).flatten())))))))))),
    version' = (if (((if ((p == "run/alice/t1/0")) Set("commit/alice", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/t1/1")) Set("commit/alice", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/bob/0")) Set("commit/alice", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/alice/bob/1")) Set("commit/alice", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/t1/0")) Set("commit/bob", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/t1/1")) Set("commit/bob", "test/t1").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/bob/0")) Set("commit/bob", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "run/bob/bob/1")) Set("commit/bob", "test/bob").map(x1 => content.get(x1)).flatten() else (if ((p == "report/alice")) Set("iterations", "test/bob").union((if ((true and true)) Set("run/alice/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/alice/t1/1") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and true)) Set("run/alice/bob/0") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/alice/bob/1") else Set())).map(x1 => content.get(x1)).flatten() else Set("iterations", "test/bob").union((if ((true and true)) Set("run/bob/t1/0") else Set())).union((if ((true and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/bob/t1/1") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and true)) Set("run/bob/bob/0") else Set())).union((if ((content.get("test/bob").exists(x1 => (x1._2 >= 1)) and content.get("iterations").exists(x1 => (x1._2 >= 1)))) Set("run/bob/bob/1") else Set())).map(x1 => content.get(x1)).flatten()))))))))) == content.get(p))) version else version.set(p, (version.get(p) + 1))),
    reads' = reads.set(p, depsNow.get(p).mapBy(x1 => version.get(x1))),
    made' = made.union(Set(p)),
    seen' = seen.set(p, depsNow.get(p).mapBy(x1 => content.get(x1))),
    wasted' = (made.contains(p) and seen.get(p).keys().forall(x1 => (seen.get(p).get(x1) == content.get(x1)))),
    since' = since.union(Set(p)),
    lastChange' = lastChange,
    clean' = clean,
  }

  action init = all {
    version' = SOURCES.union(PRODUCTS).mapBy(x1 => 0),
    content' = SOURCES.union(PRODUCTS).mapBy(x1 => (if (SOURCES.contains(x1)) Set((x1, 0)) else Set())),
    reads' = PRODUCTS.mapBy(x1 => Map()),
    made' = Set(),
    seen' = PRODUCTS.mapBy(x1 => Map()),
    wasted' = false,
    lastChange' = "",
    clean' = true,
    since' = Set(),
  }

  val ready = PRODUCTS.filter(x1 => ((needed.get(x1) and not(fresh.get(x1))) and depsNow.get(x1).forall(x2 => fresh.get(x2))))

  val first = ORDER.foldl(Set(), (a1, x1) => (if (((a1.size() == 0) and ready.contains(x1))) Set(x1) else a1))

  action step = any {
    {
      nondet x1 = SOURCES.oneOf()
      change(x1)
    },
    {
      nondet x1 = first.oneOf()
      produce(x1)
    },
  }

  val neverStale = PRODUCTS.forall(x1 => (fresh.get(x1) implies (content.get(x1) == truth.get(x1))))

  val minimal = not(wasted)

  val localEffects = (if ((clean and (lastChange != ""))) since.forall(x1 => EFFECTS.get(lastChange).contains(x1)) else true)

  val allInvariants = neverStale and minimal and localEffects
}
