// A small language, embedded in Scala, for writing makerfs's behavior as a
// formal model: one description that can be both
//
//   - run, as Scala: a simulator, and a model checker (explore, below),
//     and, later, a browser's (Scala.js); and
//   - printed, as Quint (https://quint-lang.org): TLA+'s ideas, in a
//     programmer's syntax, for its simulator and model checker (Apalache).
//
// Other printers (Lean 4, say) are another `text` for the same
// expressions. An expression is a value (E[T]) that knows both how to
// compute its T from a state, and how to write itself: a deep embedding,
// as Chisel's circuits or Slick's queries are. Scala's own `==` and `if`
// can't be given that second meaning, so they're `===` and `when`.
//
// The model's parts, as Quint has them: constants (const), state variables
// (variable), definitions over them (define), actions (action, init,
// step) that say how a state may become the next, and invariants
// (invariant) that must hold in every state reached. See core.scala.

import scala.collection.mutable
import scala.util.boundary
import scala.util.boundary.break
import scala.language.implicitConversions

// a state: each variable's value, by name
type State = Map[String, Any]

def quote(s: String): String =
  "\"" + s.flatMap {
    case '"'  => "\\\""
    case '\\' => "\\\\"
    case c    => c.toString
  } + "\""

// T, as Quint has it: its type, and a value's literal
trait Q[T]:
  def ty: String
  def show(v: T): String

object Q:
  def apply[T](t: String)(s: T => String): Q[T] = new Q[T]:
    def ty = t
    def show(v: T) = s(v)

  // (a map's type in a map's: in parentheses)
  private def inner(t: String) = if t.contains("->") then s"($t)" else t

  given Q[Boolean] = Q("bool")(_.toString)
  given Q[BigInt] = Q("int")(_.toString)
  given Q[String] = Q("str")(quote)
  given [T](using q: Q[T]): Q[Set[T]] =
    Q(s"Set[${q.ty}]")(v => v.toList.map(q.show).sorted.mkString("Set(", ", ", ")"))
  given [T](using q: Q[T]): Q[List[T]] = Q(s"List[${q.ty}]")(_.map(q.show).mkString("[", ", ", "]"))
  given [K, V](using k: Q[K], v: Q[V]): Q[Map[K, V]] =
    Q(s"${k.ty} -> ${inner(v.ty)}")(m =>
      if m.isEmpty then "Map()"
      else m.toList.map((a, b) => s"${k.show(a)} -> ${v.show(b)}").sorted.mkString("Map(", ", ", ")")
    )
  given [A, B](using a: Q[A], b: Q[B]): Q[(A, B)] =
    Q(s"(${a.ty}, ${b.ty})")((x, y) => s"(${a.show(x)}, ${b.show(y)})")

// an expression: its value in a state (run), and its Quint (text: given
// how deep in lambdas it is, so each lambda's variable has a name of its
// own)
class E[T](val run: State => T, val text: Int => String)(using val q: Q[T])

object E:
  def lit[T](v: T)(using q: Q[T]): E[T] = E(_ => v, _ => q.show(v))
  // a name, bound by Quint (a lambda's, an action's parameter), as it's
  // printed: it's never run
  def name[T: Q](n: String): E[T] = E(_ => sys.error(s"$n: unbound"), _ => n)
  // a name as it's run: its value, Env's
  def bound[T: Q](id: Int): E[T] = E(_ => Env(id).asInstanceOf[T], _ => sys.error("a bound name, printed"))

// what's bound as an expression runs: a lambda's argument, an action's, a
// choice's, each by an id of its own. (So a lambda's body is built once, and
// run for each argument, not built again for each: built, it's a tree of
// the makers' expressions, all of them.)
object Env:
  private val values = mutable.HashMap[Int, Any]()
  private var ids = 0
  def fresh(): Int = { ids += 1; ids }
  def apply(id: Int): Any = values(id)
  def bind[T](id: Int, v: Any)(f: => T): T =
    val old = values.get(id)
    values(id) = v
    try f
    finally
      old match
        case Some(o) => values(id) = o
        case None    => values -= id

given Conversion[Int, E[BigInt]] = i => E.lit(BigInt(i))
given Conversion[String, E[String]] = s => E.lit(s)
given Conversion[Boolean, E[Boolean]] = b => E.lit(b)

def lit[T: Q](v: T): E[T] = E.lit(v)

// a lambda, both ways: run, applied to a value; printed, x1 => ..., its
// name its depth
private def lam[A: Q, B](f: E[A] => E[B]): (State => A => B, Int => String) =
  val id = Env.fresh()
  lazy val body = f(E.bound[A](id))
  (s => a => Env.bind(id, a)(body.run(s)), d => { val x = s"x$d"; s"$x => ${f(E.name[A](x)).text(d + 1)}" })

private def lam2[A: Q, B: Q, C](f: (E[A], E[B]) => E[C]): (State => (A, B) => C, Int => String) =
  val (i, j) = (Env.fresh(), Env.fresh())
  lazy val body = f(E.bound[A](i), E.bound[B](j))
  (
    s => (a, b) => Env.bind(i, a)(Env.bind(j, b)(body.run(s))),
    d => { val (x, y) = (s"a$d", s"x$d"); s"($x, $y) => ${f(E.name[A](x), E.name[B](y)).text(d + 1)}" }
  )

private def infix[A, B, C: Q](a: E[A], op: String, b: E[B])(f: (A, B) => C): E[C] =
  E(s => f(a.run(s), b.run(s)), d => s"(${a.text(d)} $op ${b.text(d)})")

extension [T](a: E[T])
  def ===(b: E[T]): E[Boolean] = infix(a, "==", b)(_ == _)
  def !==(b: E[T]): E[Boolean] = infix(a, "!=", b)(_ != _)

extension (a: E[BigInt])
  def +(b: E[BigInt]): E[BigInt] = infix(a, "+", b)(_ + _)
  def -(b: E[BigInt]): E[BigInt] = infix(a, "-", b)(_ - _)
  def /(b: E[BigInt]): E[BigInt] = infix(a, "/", b)(_ / _)
  def %(b: E[BigInt]): E[BigInt] = infix(a, "%", b)(_ % _)
  def <(b: E[BigInt]): E[Boolean] = infix(a, "<", b)(_ < _)
  def <=(b: E[BigInt]): E[Boolean] = infix(a, "<=", b)(_ <= _)
  def >(b: E[BigInt]): E[Boolean] = infix(a, ">", b)(_ > _)
  def >=(b: E[BigInt]): E[Boolean] = infix(a, ">=", b)(_ >= _)

// (both sides are run, as both must mean something: a model that's only
// right when Scala's && cuts it short is wrong in Quint)
extension (a: E[Boolean])
  def &&(b: E[Boolean]): E[Boolean] = infix(a, "and", b)(_ & _)
  def ||(b: E[Boolean]): E[Boolean] = infix(a, "or", b)(_ | _)
  infix def implies(b: E[Boolean]): E[Boolean] = infix(a, "implies", b)(!_ | _)
  def unary_! : E[Boolean] = E(s => !a.run(s), d => s"not(${a.text(d)})")

private def method[A, C: Q](a: E[A], m: String, args: (Int => String)*)(f: State => C): E[C] =
  E(f, d => s"${a.text(d)}.$m(${args.map(_(d)).mkString(", ")})")

// (T: Q, in these extensions: only what the model's types are, whether or
// not a method needs Q's evidence itself: see project.scala's -Wconf)
extension [T: Q](a: E[Set[T]])
  def contains(x: E[T]): E[Boolean] = method(a, "contains", x.text)(s => a.run(s)(x.run(s)))
  def union(b: E[Set[T]]): E[Set[T]] = method(a, "union", b.text)(s => a.run(s) | b.run(s))
  def size: E[BigInt] = method(a, "size")(s => BigInt(a.run(s).size))
  def filter(f: E[T] => E[Boolean]): E[Set[T]] =
    val (r, t) = lam(f); method(a, "filter", t)(s => a.run(s).filter(r(s)))
  def map[U: Q](f: E[T] => E[U]): E[Set[U]] =
    val (r, t) = lam(f); method(a, "map", t)(s => a.run(s).map(r(s)))
  def forall(f: E[T] => E[Boolean]): E[Boolean] =
    val (r, t) = lam(f); method(a, "forall", t)(s => a.run(s).forall(r(s)))
  def exists(f: E[T] => E[Boolean]): E[Boolean] =
    val (r, t) = lam(f); method(a, "exists", t)(s => a.run(s).exists(r(s)))
  def mapBy[V: Q](f: E[T] => E[V]): E[Map[T, V]] =
    val (r, t) = lam(f); method(a, "mapBy", t)(s => a.run(s).map(x => x -> r(s)(x)).toMap)

extension [T: Q](a: E[Set[Set[T]]]) def flatten: E[Set[T]] = method(a, "flatten")(s => a.run(s).flatten)

extension [K: Q, V: Q](m: E[Map[K, V]])
  def apply(k: E[K]): E[V] =
    method(m, "get", k.text)(s => m.run(s).getOrElse(k.run(s), sys.error(s"${m.text(0)}: no ${k.run(s).toString}")))
  // (set: a key it has, a new value; put: any key)
  def set(k: E[K], v: E[V]): E[Map[K, V]] =
    method(m, "set", k.text, v.text)(s =>
      val (mm, kk) = (m.run(s), k.run(s))
      require(mm.contains(kk), s"${m.text(0)}.set: no ${kk.toString}")
      mm.updated(kk, v.run(s))
    )
  def put(k: E[K], v: E[V]): E[Map[K, V]] = method(m, "put", k.text, v.text)(s => m.run(s).updated(k.run(s), v.run(s)))
  def keys: E[Set[K]] = method(m, "keys")(s => m.run(s).keySet)

extension [T: Q](l: E[List[T]])
  def foldl[A: Q](init: E[A])(f: (E[A], E[T]) => E[A]): E[A] =
    val (r, t) = lam2(f); method(l, "foldl", init.text, t)(s => l.run(s).foldLeft(init.run(s))(r(s)))

extension [A: Q, B: Q](t: E[(A, B)])
  def _1: E[A] = E(s => t.run(s)._1, d => s"${t.text(d)}._1")
  def _2: E[B] = E(s => t.run(s)._2, d => s"${t.text(d)}._2")

def tup[A: Q, B: Q](a: E[A], b: E[B]): E[(A, B)] = E(s => (a.run(s), b.run(s)), d => s"(${a.text(d)}, ${b.text(d)})")
def setOf[T: Q](xs: E[T]*): E[Set[T]] =
  E(s => xs.map(_.run(s)).toSet, d => xs.map(_.text(d)).mkString("Set(", ", ", ")"))
def emptySet[T: Q]: E[Set[T]] = E.lit(Set.empty[T])
def emptyMap[K: Q, V: Q]: E[Map[K, V]] = E.lit(Map.empty[K, V])
// (in parentheses: what follows, .map(...) say, is the whole if's, not its
// else's)
def when[T](c: E[Boolean])(a: E[T], b: E[T]): E[T] =
  E(s => if c.run(s) then a.run(s) else b.run(s), d => s"(if (${c.text(d)}) ${a.text(d)} else ${b.text(d)})")(using a.q)

// a state variable: an expression, its value the state's
final class Var[T](val name: String)(using val vq: Q[T]) extends E[T](s => s(name).asInstanceOf[T], _ => name):
  def :=(e: E[T]): Assign = Assign(this, e)

final case class Assign(v: Var[?], e: E[?])

// an action: how a state may become the next. run: every next state it
// allows (none: it isn't enabled), each with what was chosen to reach it;
// text: as Quint has it (every variable not assigned, as it was: Quint's
// actions say all)
sealed trait Act:
  def run(s: State): List[(List[String], State)]
  def text(d: Int, ind: String, vars: List[Var[?]]): String

final case class Update(guard: E[Boolean], assigns: List[Assign]) extends Act:
  def run(s: State) = if guard.run(s) then List(Nil -> (s ++ assigns.map(a => a.v.name -> a.e.run(s)))) else Nil
  def text(d: Int, ind: String, vars: List[Var[?]]) =
    val set = assigns.map(_.v.name).toSet
    val lines = (if guard.text(d) == "true" then Nil else List(guard.text(d))) ++
      assigns.map(a => s"${a.v.name}' = ${a.e.text(d)}") ++
      vars.filterNot(v => set(v.name)).map(v => s"${v.name}' = ${v.name}")
    lines.map(l => s"$ind  $l").mkString("all {\n", ",\n", s",\n$ind}")

// (any one of set's: Quint's nondet)
final class Choose[T](set: E[Set[T]], body: E[T] => Act)(using q: Q[T]) extends Act:
  private val id = Env.fresh()
  private lazy val act = body(E.bound[T](id))
  def run(s: State) = set.run(s).toList.flatMap(x => Env.bind(id, x)(act.run(s)))
  def text(d: Int, ind: String, vars: List[Var[?]]) =
    val x = s"x$d"
    s"{\n$ind  nondet $x = ${set.text(d)}.oneOf()\n$ind  ${body(E.name[T](x)).text(d + 1, ind + "  ", vars)}\n$ind}"

final case class AnyOf(acts: List[Act]) extends Act:
  def run(s: State) = acts.flatMap(_.run(s))
  def text(d: Int, ind: String, vars: List[Var[?]]) =
    acts.map(a => s"$ind  ${a.text(d, ind + "  ", vars)}").mkString("any {\n", ",\n", s",\n$ind}")

// (a named action, given its argument: act, its body, its parameter id's)
final class Call[T](name: String, arg: E[T], id: Int, act: => Act) extends Act:
  def run(s: State) =
    val v = arg.run(s)
    Env.bind(id, v)(act.run(s)).map((l, t) => (s"$name(${arg.q.show(v)})" :: l) -> t)
  def text(d: Int, ind: String, vars: List[Var[?]]) = s"$name(${arg.text(d)})"

def all(guard: E[Boolean])(assigns: Assign*): Act = Update(guard, assigns.toList)
def choose[T](set: E[Set[T]])(body: E[T] => Act)(using q: Q[T]): Act = Choose(set, body)
def anyOf(acts: Act*): Act = AnyOf(acts.toList)

// a model: its parts, in the order they're declared (each printed as Quint
// has it), and its init, step and invariants
abstract class Model(val name: String):
  private val decls = mutable.ListBuffer[() => String]()
  private val vars = mutable.ListBuffer[Var[?]]()
  private var initial: Option[Act] = None
  private var next: Option[Act] = None
  private val invs = mutable.ListBuffer[(String, E[Boolean])]()

  protected def const[T](n: String, v: T)(using q: Q[T]): E[T] =
    decls += (() => s"pure val $n: ${q.ty} = ${q.show(v)}")
    E(_ => v, _ => n)

  protected def variable[T: Q](n: String): Var[T] =
    val v = Var[T](n)
    vars += v
    decls += (() => s"var $n: ${v.vq.ty}")
    v

  // (its value kept for the state it was last run in: what's defined is
  // used many times in a state, by what's defined after it)
  protected def define[T](n: String, e: E[T]): E[T] =
    decls += (() => s"val $n = ${e.text(1)}")
    var last: Option[(State, T)] = None
    E(
      s =>
        last match
          case Some((t, v)) if t eq s => v
          case _                      =>
            val v = e.run(s)
            last = Some(s -> v)
            v,
      _ => n
    )(using e.q)

  protected def action[T](n: String, param: String)(body: E[T] => Act)(using q: Q[T]): E[T] => Act =
    decls += (() => s"action $n($param: ${q.ty}): bool = ${body(E.name(param)).text(1, "", vars.toList)}")
    val id = Env.fresh()
    lazy val act = body(E.bound[T](id))
    arg => Call(n, arg, id, act)

  protected def init(a: Act): Unit =
    initial = Some(a)
    decls += (() => s"action init = ${a.text(1, "", vars.toList)}")

  protected def step(a: Act): Unit =
    next = Some(a)
    decls += (() => s"action step = ${a.text(1, "", vars.toList)}")

  protected def invariant(n: String, e: E[Boolean]): Unit =
    invs += n -> e
    decls += (() => s"val $n = ${e.text(1)}")

  def invariants: List[String] = invs.map(_._1).toList

  // (and allInvariants, every invariant at once: quint run --invariant=allInvariants)
  def quint: String =
    val all =
      decls.map(_()) :+ s"val allInvariants = ${if invs.isEmpty then "true" else invs.map(_._1).mkString(" and ")}"
    s"module $name {\n${all.map(_.linesIterator.map("  " + _).mkString("\n")).mkString("\n\n")}\n}\n"

  def show(s: State): String =
    vars.map(v => s"  ${v.name} = ${v.vq.asInstanceOf[Q[Any]].show(s(v.name))}").mkString("\n")

  // every state reached from init, breadth first (to `depth` steps; else
  // till there are no new ones: a finite model's all); each checked against
  // every invariant. Left: the first broken, with the steps that reach it
  // (a shortest such trace); right: how many states
  def explore(depth: Int = Int.MaxValue): Either[(String, List[(String, State)]), Int] = boundary:
    val starts = initial.get.run(Map.empty).map(_._2)
    val parent = mutable.HashMap[State, Option[(State, String)]]()
    starts.foreach(s => parent(s) = None)
    def trace(s: State): List[(String, State)] = parent(s) match
      case None         => List("init" -> s)
      case Some((p, l)) => trace(p) :+ (l -> s)
    def broken(s: State) = invs.collectFirst { case (n, e) if !e.run(s) => n }
    var frontier = starts.distinct
    var steps = 0
    while frontier.nonEmpty && steps <= depth do
      steps += 1
      for s <- frontier; n <- broken(s) do break(Left(n -> trace(s)))
      val nexts = for s <- frontier; (l, t) <- next.get.run(s) if !parent.contains(t) yield
        parent(t) = Some(s -> l.mkString(", "))
        t
      frontier = nexts.distinct
      if parent.size > 100000 then System.err.println(s"$name: $steps steps, ${parent.size} states")
    Right(parent.size)
