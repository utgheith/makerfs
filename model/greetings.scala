// example/greetings's tree, in miniature, for the core alone (tracking.scala):
//
//   names ── list ── count ── summary     (count: how many names, roughly)
//              └─────────────── alice     (and style, then greeting or formal)
//
//   - alice reads style first, and then the greeting it names: a dynamic
//     read set (--bug declared misses it).
//   - count keeps only part of what it reads (each version halved), so it
//     often makes what was there: early cutoff keeps summary as it was
//     (--bug no-cutoff makes it again for nothing).

import scala.language.implicitConversions

object Greetings extends Tree:
  def name = "greetings"
  def sources = Set("names", "style", "greeting", "formal")
  def products = List("list", "count", "summary", "alice")
  def max = Map[String, BigInt]("names" -> 2, "style" -> 1, "greeting" -> 1, "formal" -> 1)

  def deps(p: String, bug: String, c: String => E[Content]): E[Set[String]] = p match
    case "list"    => setOf("names")
    case "count"   => setOf("list")
    case "summary" => setOf("count")
    case "alice"   =>
      // (style's content is its version: even, greeting; odd, formal)
      when(c("style").exists(t => t._2 % 2 === 1))(setOf("style", "list", "formal"), setOf("style", "list", "greeting"))

  override def output(p: String, c: String => E[Content]): Option[E[Content]] = p match
    case "count" => Some(c("list").map(t => tup(t._1, t._2 / 2)))
    case _       => None

  override def declared(p: String, c: String => E[Content]): E[Set[String]] = p match
    case "alice" => setOf("style", "list")
    case _       => deps(p, "", c)
