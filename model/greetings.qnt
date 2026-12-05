module greetings {
  pure val SOURCES: Set[str] = Set("formal", "greeting", "names", "style")

  pure val PRODUCTS: Set[str] = Set("alice", "count", "list", "summary")

  pure val ORDER: List[str] = ["list", "count", "summary", "alice"]

  pure val DEMAND_ORDER: List[str] = ["alice", "summary", "count", "list"]

  pure val MAX: str -> int = Map("formal" -> 1, "greeting" -> 1, "names" -> 2, "style" -> 1)

  pure val ROOTS: Set[str] = Set("alice", "count", "list", "summary")

  pure val EFFECTS: str -> Set[str] = Map("formal" -> Set("alice", "count", "list", "summary"), "greeting" -> Set("alice", "count", "list", "summary"), "names" -> Set("alice", "count", "list", "summary"), "style" -> Set("alice", "count", "list", "summary"))

  var version: str -> int

  var content: str -> Set[(str, int)]

  var reads: str -> (str -> int)

  var made: Set[str]

  var seen: str -> (str -> Set[(str, int)])

  var wasted: bool

  var lastChange: str

  var clean: bool

  var since: Set[str]

  val depsNow = PRODUCTS.mapBy(x1 => (if ((x1 == "list")) Set("names") else (if ((x1 == "count")) Set("list") else (if ((x1 == "summary")) Set("count") else (if (content.get("style").exists(x2 => ((x2._2 % 2) == 1))) Set("style", "list", "formal") else Set("style", "list", "greeting"))))))

  val truth = ORDER.foldl(SOURCES.mapBy(x1 => content.get(x1)), (a1, x1) => a1.put(x1, (if ((x1 == "list")) Set("names").map(x2 => a1.get(x2)).flatten() else (if ((x1 == "count")) a1.get("list").map(x2 => (x2._1, (x2._2 / 2))) else (if ((x1 == "summary")) Set("count").map(x2 => a1.get(x2)).flatten() else (if (a1.get("style").exists(x2 => ((x2._2 % 2) == 1))) Set("style", "list", "formal") else Set("style", "list", "greeting")).map(x2 => a1.get(x2)).flatten())))))

  val fresh = ORDER.foldl(SOURCES.mapBy(x1 => true), (a1, x1) => a1.put(x1, (made.contains(x1) and reads.get(x1).keys().forall(x2 => (if (reads.get(x1).keys().contains(x2)) ((reads.get(x1).get(x2) == version.get(x2)) and a1.get(x2)) else false)))))

  val needed = DEMAND_ORDER.foldl(Map(), (a1, x1) => a1.put(x1, (ROOTS.contains(x1) or a1.keys().exists(x2 => (a1.get(x2) and depsNow.get(x2).contains(x1))))))

  action change(src: str): bool = all {
    ((version.get(src) < MAX.get(src)) and true),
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
    content' = content.set(p, (if ((p == "list")) Set("names").map(x1 => content.get(x1)).flatten() else (if ((p == "count")) content.get("list").map(x1 => (x1._1, (x1._2 / 2))) else (if ((p == "summary")) Set("count").map(x1 => content.get(x1)).flatten() else (if (content.get("style").exists(x1 => ((x1._2 % 2) == 1))) Set("style", "list", "formal") else Set("style", "list", "greeting")).map(x1 => content.get(x1)).flatten())))),
    version' = (if (((if ((p == "list")) Set("names").map(x1 => content.get(x1)).flatten() else (if ((p == "count")) content.get("list").map(x1 => (x1._1, (x1._2 / 2))) else (if ((p == "summary")) Set("count").map(x1 => content.get(x1)).flatten() else (if (content.get("style").exists(x1 => ((x1._2 % 2) == 1))) Set("style", "list", "formal") else Set("style", "list", "greeting")).map(x1 => content.get(x1)).flatten()))) == content.get(p))) version else version.set(p, (version.get(p) + 1))),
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
