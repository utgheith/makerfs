// The grader's tree (DESIGN.md, "Example: the grader"), in miniature, on
// the core (tracking.scala): two students, a staff test and a student's
// own, and a project's runs of each test.
//
//   commit/S        S's commit (a push: a new version)
//   test/t1         the staff's test
//   test/bob        bob's own test, run on everyone's code under an alias
//                   (version 0: he hasn't written one yet)
//   iterations      runs of each test: 1, then 2
//
//   run/S/T/N       run N of test T on S's code: reads commit/S and test/T,
//                   and nothing else (so it's kept as long as they are)
//   report/S        S's results: reads iterations and which tests there
//                   are, and so the runs those call for (a dynamic read set)
//
// The reports are what's read (the roots): a run is made only when a
// report needs it. Each change comes once all that's needed is made (a
// round of grading ends before the next push): Tree.settled.
//
// localEffects checks the grader's README's rules ("For students"): a push makes
// again only the pusher's runs and report; a test changed or added, only
// its runs (on everyone's code) and the reports; more iterations, only the
// new runs and the reports.
//
// Its bugs, a grader's that'd break those rules:
//
//   runs-read-iterations   a run reads iterations too: more iterations
//                          would run every test again
//   shared-checkout        a run reads every student's commit (one checkout
//                          for all): a push would run everyone's again

import scala.language.implicitConversions

object Grader extends Tree:
  val students = List("alice", "bob")
  val tests = List("t1", "bob")
  val iterations = List(0, 1)

  def run(s: String, t: String, n: Int) = s"run/$s/$t/$n"
  val runs = for s <- students; t <- tests; n <- iterations yield run(s, t, n)

  def name = "grader"
  def sources = students.map("commit/" + _).toSet ++ tests.map("test/" + _) + "iterations"
  def products = runs ++ students.map("report/" + _)
  def max = sources.map(_ -> BigInt(1)).toMap + ("test/bob" -> BigInt(2))
  override def roots = students.map("report/" + _).toSet
  override def bugs = List("runs-read-iterations", "shared-checkout")
  // (a push, or a test changed, once the last is graded: see Tree.settled)
  override def settled = true

  // (bob's test is there once he's written it; run 1 once there are 2)
  def there(t: String, c: String => E[Content]): E[Boolean] =
    if t == "bob" then c("test/bob").exists(v => v._2 >= 1) else lit(true)
  def wanted(n: Int, c: String => E[Content]): E[Boolean] =
    if n == 0 then lit(true) else c("iterations").exists(v => v._2 >= 1)

  def deps(p: String, bug: String, c: String => E[Content]): E[Set[String]] = p.split("/").toList match
    case List("run", s, t, _) =>
      val code = if bug == "shared-checkout" then students.map("commit/" + _) else List(s"commit/$s")
      val more = if bug == "runs-read-iterations" then List("iterations") else Nil
      setOf((code ++ more :+ s"test/$t").map(lit(_))*)
    case List("report", s) =>
      (for t <- tests; n <- iterations yield (t, n)).foldLeft(setOf[String]("iterations", "test/bob")) {
        case (acc, (t, n)) => acc.union(when(there(t, c) && wanted(n, c))(setOf(run(s, t, n)), emptySet[String]))
      }
    case _ => sys.error(s"$p: not a product")

  override def effects(source: String): Set[String] =
    val reports = students.map("report/" + _).toSet
    source.split("/").toList match
      case List("commit", s) => runs.filter(_.startsWith(s"run/$s/")).toSet + s"report/$s"
      case List("test", t)   => runs.filter(_.split("/")(2) == t).toSet ++ reports
      case _                 => runs.filter(_.endsWith("/1")).toSet ++ reports
