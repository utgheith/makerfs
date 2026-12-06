// Checks the models (tracking.scala, on each tree), and writes them as Quint.
//
//   scala-cli run model                          every tree: explores every
//                                                state, and checks each
//                                                invariant
//   scala-cli run model -- --tree grader         one tree (greetings, grader)
//   scala-cli run model -- --tree greetings --bug shallow
//                                                with a bug (tracking.scala's,
//                                                or the tree's): the shortest
//                                                way it breaks something
//   scala-cli run model -- --quint DIR           also writes DIR/TREE.qnt
//   scala-cli run model -- --depth N             only N steps from the start

import java.nio.file.{Files, Path}

val trees = List(Greetings, Grader)

@main def check(args: String*): Unit =
  def after(flag: String) = args.indexOf(flag) match
    case -1 => None
    case i  => Some(args(i + 1))
  val chosen = after("--tree") match
    case None    => trees
    case Some(n) =>
      trees.filter(_.name == n).ensuring(_.nonEmpty, s"--tree $n: not one of ${trees.map(_.name).mkString(", ")}")
  var broken = false
  for t <- chosen do
    val m = Tracking(t, bug = after("--bug").getOrElse(""))
    for dir <- after("--quint") do
      val f = Path.of(dir, s"${t.name}.qnt")
      Files.writeString(f, m.quint)
      println(s"wrote ${f.toString}")
    m.explore(after("--depth").fold(Int.MaxValue)(_.toInt)) match
      case Right(n)           => println(s"${t.name}: ${m.invariants.mkString(", ")}: hold in all $n states")
      case Left((inv, trace)) =>
        broken = true
        println(s"${t.name}: $inv is broken, ${trace.size - 1} steps from the start:")
        for ((label, s), i) <- trace.zipWithIndex do println(s"\n$i. $label\n${m.show(s)}")
  if broken then sys.exit(1)
