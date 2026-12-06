// makerfs's core, as a model (see dsl.scala): dependency tracking, for any
// tree of files (a Tree: greetings.scala's, grader.scala's). Files are
// sources, which people change, or products, which a production makes from
// what it reads.
//
//   - Each file has a version, raised when its content changes.
//   - A production records what it read, and the version of each: its read
//     set (DESIGN.md, "Transactions"). What it reads may depend on what it
//     reads first (a dynamic read set).
//   - A product is fresh if it's been made, and everything it read is still
//     of the version it read, and fresh itself: transitively. A source is
//     always fresh.
//   - Only what's needed is produced: a root (what someone reads), or what
//     something needed reads. And only once it isn't fresh, and all it'll
//     read is (a read of it produces those first).
//   - A production that makes what was there already keeps its version
//     (early cutoff): what read it stays fresh.
//
// What's checked, in every state:
//
//   neverStale   a fresh product's content is what it'd be if everything
//                were made again now. (A content, here, is the set of
//                (source, version) pairs it was made from: exactly what's
//                needed to tell.)
//   minimal      no production is wasted: each has something it read last
//                time that has changed since.
//   localEffects what's produced after a change (everything needed fresh
//                before it) is what the tree says that change may make
//                again (Tree.effects): the grader's rules, as its README
//                says them.
//
// The bugs (--bug): each a way to get it wrong, for the checker to find.
//
//   shallow      freshness checked one level deep only
//   declared     freshness checks a list of inputs declared up front (as a
//                Makefile's), not what was read
//   no-cutoff    every production raises the version
//   (and a tree's own: Tree.bugs)

import scala.annotation.unused
import scala.language.implicitConversions

type Content = Set[(String, BigInt)]

// a tree of files, and its makers: what each product reads, given each
// file's content (c), and what it makes of it. These are Scala functions
// that build expressions, for a product named in Scala: Tracking writes
// them out for each product (as a macro is), so they're said once
trait Tree:
  def name: String
  def sources: Set[String]
  // (each after what it may read: freshness, and what's true, are computed
  // in this order, as Quint has no recursion)
  def products: List[String]
  // (how many times each source may change: a finite model)
  def max: Map[String, BigInt]
  // (what's read from outside: what's needed)
  def roots: Set[String] = products.toSet
  def deps(p: String, bug: String, c: String => E[Content]): E[Set[String]]
  // (None: all it read)
  def output(p: String, c: String => E[Content]): Option[E[Content]] = None
  // (for --bug declared: what a Makefile would have said it reads)
  def declared(p: String, c: String => E[Content]): E[Set[String]] = deps(p, "", c)
  // (what a change of the source may make again; all, if it doesn't say)
  def effects(@unused source: String): Set[String] = products.toSet
  def bugs: List[String] = Nil
  // (whether a source changes only once all that's needed is fresh: an
  // assumption, as a grading round ends before the next push, that keeps
  // the states few; else a change may come at any time)
  def settled: Boolean = false

class Tracking(t: Tree, bug: String) extends Model(t.name):
  require(
    (List("", "shallow", "declared", "no-cutoff") ++ t.bugs).contains(bug),
    s"--bug $bug: not one of shallow, declared, no-cutoff${t.bugs.map(", " + _).mkString}"
  )

  val SOURCES = const("SOURCES", t.sources)
  val PRODUCTS = const("PRODUCTS", t.products.toSet)
  val ORDER = const("ORDER", t.products)
  val DEMAND_ORDER = const("DEMAND_ORDER", t.products.reverse)
  val MAX = const("MAX", t.max)
  val ROOTS = const("ROOTS", t.roots)
  val EFFECTS = const("EFFECTS", t.sources.map(s => s -> t.effects(s)).toMap)

  val version = variable[Map[String, BigInt]]("version")
  val content = variable[Map[String, Content]]("content")
  val reads = variable[Map[String, Map[String, BigInt]]]("reads")
  val made = variable[Set[String]]("made")
  // (ghost state, for the properties alone: what each production read, by
  // content, and whether the last step was a production that needn't have
  // been; the last change, whether all that was needed was fresh before
  // it, and what's been produced since)
  val seen = variable[Map[String, Map[String, Content]]]("seen")
  val wasted = variable[Boolean]("wasted")
  val lastChange = variable[String]("lastChange")
  val clean = variable[Boolean]("clean")
  val since = variable[Set[String]]("since")

  // the tree's f for product p (p, an expression: its name tested against
  // each product's, in turn)
  private def byName[T](p: E[String], f: String => E[T]): E[T] =
    t.products.init.foldRight(f(t.products.last))((n, rest) => when(p === n)(f(n), rest))

  private def deps(p: E[String], c: E[String] => E[Content]): E[Set[String]] =
    byName(p, n => t.deps(n, bug, x => c(x)))
  private def output(p: E[String], c: E[String] => E[Content]): E[Content] =
    byName(p, n => t.output(n, x => c(x)).getOrElse(t.deps(n, bug, x => c(x)).map(q => c(q)).flatten))

  // what each product reads, given what's there now
  val depsNow = define("depsNow", PRODUCTS.mapBy(p => deps(p, q => content(q))))

  // what each file's content would be, everything made again now
  val truth = define("truth", ORDER.foldl(SOURCES.mapBy(s => content(s))) { (m, p) => m.put(p, output(p, q => m(q))) })

  // whether each file is fresh
  val fresh = define(
    "fresh",
    ORDER.foldl(SOURCES.mapBy(_ => lit(true))) { (m, p) =>
      val read =
        if bug == "declared" then byName(p, n => t.declared(n, x => content(x)))
        else reads(p).keys
      m.put(
        p,
        made.contains(p) && read.forall(q =>
          when(reads(p).keys.contains(q))(
            reads(p)(q) === version(q) && (if bug == "shallow" then lit(true) else m(q)),
            false
          )
        )
      )
    }
  )

  // whether each product is needed: a root, or read by one that is
  val needed = define(
    "needed",
    DEMAND_ORDER.foldl(emptyMap[String, Boolean]) { (m, p) =>
      m.put(p, ROOTS.contains(p) || m.keys.exists(r => m(r) && depsNow(r).contains(p)))
    }
  )

  val change = action[String]("change", "src") { s =>
    val now = PRODUCTS.forall(p => needed(p) implies fresh(p))
    all(version(s) < MAX(s) && (if t.settled then now else lit(true)))(
      version := version.set(s, version(s) + 1),
      content := content.set(s, setOf(tup(s, version(s) + 1))),
      wasted := false,
      lastChange := s,
      clean := now,
      since := emptySet[String]
    )
  }

  val produce = action[String]("produce", "p") { p =>
    val read = depsNow(p)
    val now = output(p, q => content(q))
    val same = if bug == "no-cutoff" then lit(false) else now === content(p)
    all(needed(p) && !fresh(p) && read.forall(q => fresh(q)))(
      content := content.set(p, now),
      version := when(same)(version, version.set(p, version(p) + 1)),
      reads := reads.set(p, read.mapBy(q => version(q))),
      made := made.union(setOf(p)),
      seen := seen.set(p, read.mapBy(q => content(q))),
      // (wasted: made before, and all it read then is as it was)
      wasted := made.contains(p) && seen(p).keys.forall(q => seen(p)(q) === content(q)),
      since := since.union(setOf(p))
    )
  }

  init(
    all(true)(
      version := SOURCES.union(PRODUCTS).mapBy(_ => 0),
      content := SOURCES
        .union(PRODUCTS)
        .mapBy(f => when(SOURCES.contains(f))(setOf(tup(f, 0)), emptySet[(String, BigInt)])),
      reads := PRODUCTS.mapBy(_ => emptyMap[String, BigInt]),
      made := emptySet[String],
      seen := PRODUCTS.mapBy(_ => emptyMap[String, Content]),
      wasted := false,
      lastChange := "",
      clean := true,
      since := emptySet[String]
    )
  )

  // what may be produced now; and of it, the first in ORDER alone. (Which
  // goes first doesn't matter: a production reads only what's fresh, and
  // another's doesn't change that. So one order stands for them all, as a
  // partial-order reduction has it, and there are far fewer states to see.)
  val ready = define("ready", PRODUCTS.filter(p => needed(p) && !fresh(p) && depsNow(p).forall(q => fresh(q))))
  val first = define(
    "first",
    ORDER.foldl(emptySet[String]) { (acc, p) => when(acc.size === 0 && ready.contains(p))(setOf(p), acc) }
  )

  step(anyOf(choose(SOURCES)(change), choose(first)(produce)))

  invariant("neverStale", PRODUCTS.forall(p => fresh(p) implies (content(p) === truth(p))))
  invariant("minimal", !wasted)
  invariant(
    "localEffects",
    when(clean && (lastChange !== ""))(since.forall(p => EFFECTS(lastChange).contains(p)), true)
  )
