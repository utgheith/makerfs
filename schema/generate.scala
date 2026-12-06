// The formats makerfs shares (formats.scala), as Scala case classes that
// derive Generator: the type class that knows what a type is, and so how
// to write it in Rust (serde) and Python (dataclasses), for the programs
// that read and write it. One description, its bindings generated from it
// directly (as an IDL's are, protobuf's, Thrift's): run from the top of
// the source tree,
//
//   scala-cli run schema -- [OUT]      (make schema)
//
// writes OUT/src/formats.rs, OUT/tools/mformats.py, and a JSON Schema
// (2020-12) of each root, OUT/schema/json/NAME.schema.json, for any other
// reader, and for editors (Taplo's TOML completion: see .taplo.toml); and
// of the tools' settings in local.toml, a table each, local.schema.json;
// and each program's NAME.toml, its settings' defaults (makerfs.toml,
// tools/mdeps.toml, ...)
// (OUT: ., the source tree, where they're checked in; tests/run.sh gives
// another, to see that they're current). The comment just above a case
// class, or a field, in formats.scala (// lines) is its description in
// each: a doc comment, a docstring, a description. What a format can be
// made of:
//
//   Boolean, Int, Long, Double, String   bool, i32, i64, f64, String
//   Option[T]                            null, or T (a field missing: null)
//   List[T], Map[String, T]              an array, an object of Ts
//   (A, B), (A, B, C), ...               an array, each in its place
//   a case class deriving Generator      an object, its fields by name
//   Rest (a case class's last field)     the object's other fields, kept
//                                        as they are (a newer writer's);
//                                        without it, they're refused (a
//                                        setting misspelled, say)

import java.nio.file.{Files, Path}
import scala.compiletime.{constValue, erasedValue, summonInline}
import scala.deriving.Mirror

// what a type is, as JSON has it
enum Ty:
  case Bool, I32, I64, F64, Str, Rest
  case Opt(of: Ty)
  case Seq(of: Ty)
  case Dict(of: Ty)
  case Tup(of: List[Ty])
  // (its fields as a function: a type may be in itself, through a List)
  case Struct(name: String, fields: () => List[(String, Ty)])

// a case class's last field: the object's fields the class doesn't name
final class Rest

// JSON, its objects' fields in the order given
enum J:
  case Obj(fields: (String, J)*)
  case Arr(items: J*)
  case Str(s: String)
  case Num(n: BigInt)
  case Bool(b: Boolean)
  case Dbl(d: Double)
  case Null

  // an object's fields, and `more`
  def and(more: List[(String, J)]): J = this match
    case Obj(fs*) => Obj(fs ++ more*)
    case j        => if more.isEmpty then j else sys.error(s"not an object: ${j.toString}")

  def show(indent: String = ""): String =
    val in = indent + "  "
    this match
      case Obj()    => "{}"
      case Obj(fs*) => fs.map((k, v) => s"$in${qq(k)}: ${v.show(in)}").mkString("{\n", ",\n", s"\n$indent}")
      case Arr()    => "[]"
      case Arr(xs*) => xs.map(in + _.show(in)).mkString("[\n", ",\n", s"\n$indent]")
      case Str(s)   => qq(s)
      case Num(n)   => n.toString
      case Bool(b)  => b.toString
      case Dbl(d)   => d.toString
      case Null     => "null"

def qq(s: String): String =
  s.flatMap {
    case '"'          => "\\\""
    case '\\'         => "\\\\"
    case c if c < ' ' => f"\\u${c.toInt}%04x"
    case c            => c.toString
  }.mkString("\"", "", "\"")

// what a T is (ty), and a T's value, as JSON has it (a default's, say)
trait Generator[T]:
  def ty: Ty
  def value(v: T): J

object Generator:
  def of[T](t: => Ty)(enc: T => J): Generator[T] = new Generator[T]:
    lazy val ty = t
    def value(v: T) = enc(v)

  given Generator[Boolean] = of(Ty.Bool)(J.Bool(_))
  given Generator[Int] = of(Ty.I32)(J.Num(_))
  given Generator[Long] = of(Ty.I64)(J.Num(_))
  given Generator[Double] = of(Ty.F64)(J.Dbl(_))
  given Generator[String] = of(Ty.Str)(J.Str(_))
  given Generator[Rest] = of(Ty.Rest)(_ => J.Obj())
  given [T](using g: Generator[T]): Generator[Option[T]] = of(Ty.Opt(g.ty))(_.fold(J.Null)(g.value))
  given [T](using g: Generator[T]): Generator[List[T]] = of(Ty.Seq(g.ty))(v => J.Arr(v.map(g.value)*))
  given [T](using g: Generator[T]): Generator[Map[String, T]] =
    of(Ty.Dict(g.ty))(v => J.Obj(v.toList.map((k, x) => k -> g.value(x))*))
  inline given [T <: NonEmptyTuple]: Generator[T] =
    lazy val gens = generatorsOf[T]
    of(Ty.Tup(gens.map(_.ty)))(v => J.Arr(gens.zip(v.productIterator).map(_.value(_))*))

  // a case class: `derives Generator`
  inline def derived[T](using m: Mirror.ProductOf[T]): Generator[T] =
    val labels = labelsOf[m.MirroredElemLabels]
    lazy val gens = generatorsOf[m.MirroredElemTypes]
    of[T](Ty.Struct(constValue[m.MirroredLabel], () => labels.zip(gens.map(_.ty)))): v =>
      val fields = labels
        .zip(gens)
        .zip(v.asInstanceOf[Product].productIterator)
        .flatMap:
          case ((_, g), _) if g.ty == Ty.Rest => Nil // (a Rest's fields: none, in a value made here)
          case ((f, g), x)                    => List(f -> g.value(x))
      J.Obj(fields*)

  inline def generatorsOf[L <: Tuple]: List[Generator[Any]] = inline erasedValue[L] match
    case _: EmptyTuple => Nil
    case _: (h *: t)   => summonInline[Generator[h]].asInstanceOf[Generator[Any]] :: generatorsOf[t]

  inline def labelsOf[L <: Tuple]: List[String] = inline erasedValue[L] match
    case _: EmptyTuple => Nil
    case _: (h *: t)   => constValue[h].asInstanceOf[String] :: labelsOf[t]

// a program's settings: its name, their defaults (a case class's value,
// its parameters' defaults, say: Mdeps()), and its NAME.toml, generated
// from them: `file`, from the top ("": tools/NAME.toml)
final case class Tool[T](name: String, defaults: T, file: String = "")(using g: Generator[T]):
  def path: String = if file.isEmpty then s"tools/$name.toml" else file
  def struct: Ty.Struct = g.ty match
    case s: Ty.Struct => s
    case t            => sys.error(s"$name's settings: a case class, not ${t.toString}")
  def values: Map[String, J] = g.value(defaults) match
    case J.Obj(fs*) => fs.toMap
    case j          => sys.error(s"$name's defaults: an object, not ${j.toString}")

// the case classes the roots are made of, each once, each after those
// it's made of (Rest checked: a case class's last field, once)
def structs(roots: List[Ty]): List[Ty.Struct] =
  val seen = collection.mutable.LinkedHashMap[String, Ty.Struct]()
  def walk(t: Ty): Unit = t match
    case s @ Ty.Struct(name, fields) if !seen.contains(name) =>
      seen(name) = s // (first: a type in itself ends here)
      val fs = fields()
      for case ((f, Ty.Rest), i) <- fs.zipWithIndex if i != fs.size - 1 do
        sys.error(s"$name.$f: Rest, not its last field")
      fs.foreach((_, t) => walk(t))
      seen.update(name, s) // (after what it's made of)
    case Ty.Opt(t)  => walk(t)
    case Ty.Seq(t)  => walk(t)
    case Ty.Dict(t) => walk(t)
    case Ty.Tup(ts) => ts.foreach(walk)
    case _          =>
  roots.foreach(walk)
  seen.values.toList

val made = "generated from schema/formats.scala by schema/generate.scala (make schema): don't edit"

// what the sources say of each case class and field: the // lines just
// above it, by (class, "") and (class, field). Read from the source, as
// Scala gives a derivation its names, not its comments.
object Docs:
  private val classRe = """case class (\w+)\b.*""".r
  private val fieldRe = """`?([\w-]+)`?\s*:.*""".r
  private var docs = Map[(String, String), List[String]]()

  def load(dir: Path): Unit =
    val files = if Files.isDirectory(dir) then Files.list(dir).toArray.map(_.asInstanceOf[Path]) else Array[Path]()
    for f <- files.sortBy(_.toString) if f.toString.endsWith(".scala") do
      var pending = List[String]()
      var cls = ""
      for line <- Files.readAllLines(f).toArray.map(_.asInstanceOf[String]) do
        val t = line.trim
        if t.startsWith("//") && !t.startsWith("//>") then pending :+= t.stripPrefix("//").trim
        else
          t match
            case classRe(name) =>
              cls = name
              if pending.nonEmpty then docs += (name, "") -> pending
            case _ if t.startsWith(")")                         => cls = ""
            case fieldRe(name) if cls != "" && pending.nonEmpty => docs += (cls, name) -> pending
            case _                                              =>
          pending = Nil

  def apply(cls: String, field: String = ""): List[String] = docs.getOrElse((cls, field), Nil)

// a name as an identifier: - as _, and a keyword's way round it
def ident(name: String, keywords: Set[String], escape: String => String): String =
  val i = name.replace('-', '_')
  if keywords(i) then escape(i) else i

object Rust:
  val keywords = Set(
    "as",
    "break",
    "const",
    "continue",
    "crate",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
    "async",
    "await",
    "dyn",
    "abstract",
    "become",
    "box",
    "do",
    "final",
    "macro",
    "override",
    "priv",
    "typeof",
    "unsized",
    "virtual",
    "yield",
    "try",
    "gen"
  )

  def ty(t: Ty): String = t match
    case Ty.Bool            => "bool"
    case Ty.I32             => "i32"
    case Ty.I64             => "i64"
    case Ty.F64             => "f64"
    case Ty.Str             => "String"
    case Ty.Rest            => "serde_json::Map<String, serde_json::Value>"
    case Ty.Opt(t)          => s"Option<${ty(t)}>"
    case Ty.Seq(t)          => s"Vec<${ty(t)}>"
    case Ty.Dict(t)         => s"std::collections::BTreeMap<String, ${ty(t)}>"
    case Ty.Tup(ts)         => ts.map(ty).mkString("(", ", ", ")")
    case Ty.Struct(name, _) => name

  def apply(roots: List[Ty], tools: List[String]): String =
    val out = StringBuilder(s"// $made\n")
    out ++= "// (not every format's makerfs's to use: some are the tools')\n#![allow(dead_code)]\n"
    for Ty.Struct(name, fields) <- structs(roots) do
      out ++= "\n"
      for d <- Docs(name) do out ++= s"/// $d\n"
      out ++= s"#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]\n"
      if !fields().exists(_._2 == Ty.Rest) then out ++= "#[serde(deny_unknown_fields)]\n"
      out ++= s"pub struct $name {\n"
      for (f, t) <- fields() do
        val i = ident(f, keywords, "r#" + _)
        for d <- Docs(name, f) do out ++= s"    /// $d\n"
        if t == Ty.Rest then out ++= "    #[serde(flatten)]\n"
        else if i.stripPrefix("r#") != f then out ++= s"    #[serde(rename = \"$f\")]\n"
        out ++= s"    pub $i: ${ty(t)},\n"
      out ++= "}\n"
    out ++= "\n/// the programs with settings: local.toml's tables, a table each, and no other\n"
    out ++= "#[rustfmt::skip] // (one a line, however many)\n"
    out ++= s"pub const TOOLS: [&str; ${tools.size}] = [\n${tools.map(n => s"    ${qq(n)},\n").mkString}];\n"
    out.toString

object Python:
  val keywords = Set(
    "False",
    "None",
    "True",
    "and",
    "as",
    "assert",
    "async",
    "await",
    "break",
    "class",
    "continue",
    "def",
    "del",
    "elif",
    "else",
    "except",
    "finally",
    "for",
    "from",
    "global",
    "if",
    "import",
    "in",
    "is",
    "lambda",
    "nonlocal",
    "not",
    "or",
    "pass",
    "raise",
    "return",
    "try",
    "while",
    "with",
    "yield"
  )

  def ty(t: Ty): String = t match
    case Ty.Bool            => "bool"
    case Ty.I32 | Ty.I64    => "int"
    case Ty.F64             => "float"
    case Ty.Str             => "str"
    case Ty.Rest            => "dict[str, Any]"
    case Ty.Opt(t)          => s"${ty(t)} | None"
    case Ty.Seq(t)          => s"list[${ty(t)}]"
    case Ty.Dict(t)         => s"dict[str, ${ty(t)}]"
    case Ty.Tup(ts)         => ts.map(ty).mkString("tuple[", ", ", "]")
    case Ty.Struct(name, _) => name

  // a decoder: (value, where it is) to t, or ValueError
  def decoder(t: Ty): String = t match
    case Ty.Bool            => "_bool"
    case Ty.I32 | Ty.I64    => "_int"
    case Ty.F64             => "_float"
    case Ty.Str             => "_str"
    case Ty.Rest            => sys.error("Rest: a case class's last field only")
    case Ty.Opt(t)          => s"_opt(${decoder(t)})"
    case Ty.Seq(t)          => s"_list(${decoder(t)})"
    case Ty.Dict(t)         => s"_dict(${decoder(t)})"
    case Ty.Tup(ts)         => ts.map(decoder).mkString(s"_tuple${ts.size}(", ", ", ")")
    case Ty.Struct(name, _) => s"$name.from_json"

  // `e`, a t, as JSON has it (`depth`: for the names comprehensions take)
  def encode(t: Ty, e: String, depth: Int = 0): String =
    val x = s"x$depth"
    t match
      case Ty.Opt(t) =>
        val inner = encode(t, e, depth)
        if inner == e then e else s"None if $e is None else $inner"
      case Ty.Seq(t)       => s"[${encode(t, x, depth + 1)} for $x in $e]"
      case Ty.Dict(t)      => s"{k$depth: ${encode(t, x, depth + 1)} for k$depth, $x in $e.items()}"
      case Ty.Tup(ts)      => ts.zipWithIndex.map((t, i) => encode(t, s"$e[$i]", depth)).mkString("[", ", ", "]")
      case Ty.Struct(_, _) => s"$e.to_json()"
      case _               => e

  def tuples(t: Ty): Set[Int] = t match
    case Ty.Opt(t)  => tuples(t)
    case Ty.Seq(t)  => tuples(t)
    case Ty.Dict(t) => tuples(t)
    case Ty.Tup(ts) => ts.flatMap(tuples).toSet + ts.size
    case _          => Set()

  val prelude = """
from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

type Decoder[T] = Callable[[Any, str], T]


def _bool(v: Any, at: str) -> bool:
    if not isinstance(v, bool):
        raise ValueError(f"{at}: not true or false: {v!r}")
    return v


def _int(v: Any, at: str) -> int:
    if not isinstance(v, int) or isinstance(v, bool):
        raise ValueError(f"{at}: not a whole number: {v!r}")
    return v


def _float(v: Any, at: str) -> float:
    if not isinstance(v, (int, float)) or isinstance(v, bool):
        raise ValueError(f"{at}: not a number: {v!r}")
    return float(v)


def _str(v: Any, at: str) -> str:
    if not isinstance(v, str):
        raise ValueError(f"{at}: not a string: {v!r}")
    return v


def _opt[T](f: Decoder[T]) -> Decoder[T | None]:
    return lambda v, at: None if v is None else f(v, at)


def _list[T](f: Decoder[T]) -> Decoder[list[T]]:
    def d(v: Any, at: str) -> list[T]:
        if not isinstance(v, list):
            raise ValueError(f"{at}: not an array: {v!r}")
        return [f(x, f"{at}[{i}]") for i, x in enumerate(v)]
    return d


def _dict[T](f: Decoder[T]) -> Decoder[dict[str, T]]:
    def d(v: Any, at: str) -> dict[str, T]:
        return {k: f(x, f"{at}.{k}") for k, x in _object(v, at).items()}
    return d


def _array(v: Any, at: str, n: int) -> list[Any]:
    if not isinstance(v, list) or len(v) != n:
        raise ValueError(f"{at}: not an array of {n}: {v!r}")
    return v


def _object(v: Any, at: str) -> dict[str, Any]:
    if not isinstance(v, dict):
        raise ValueError(f"{at}: not an object: {v!r}")
    return v


def _only(o: dict[str, Any], names: tuple[str, ...], at: str) -> None:
    unknown = sorted(set(o) - set(names))
    if unknown:
        raise ValueError(f"{at}: {', '.join(unknown)}: not one of its fields ({', '.join(names)})")


def _field(o: dict[str, Any], name: str, at: str) -> Any:
    if name not in o:
        raise ValueError(f"{at}: no {name}")
    return o[name]
"""

  // lines as a docstring, indented
  def docstring(lines: List[String], indent: String): String = lines match
    case Nil       => ""
    case List(one) => s"$indent\"\"\"$one\"\"\"\n"
    case _         => lines.map(indent + _).mkString(s"$indent\"\"\"\n", "\n", s"\n$indent\"\"\"\n")

  // _tupleN, for the Ns used: (f0, ..., fN-1) to a decoder of tuple[...]
  def tuple(n: Int): String =
    val vars = List("A", "B", "C") ++ (3 until n).map(i => s"T$i")
    val (ps, ts) = (0 until n).map(i => s"f$i: Decoder[${vars(i)}]").mkString(", ") -> vars.take(n).mkString(", ")
    val items = (0 until n).map(i => s"f$i(a[$i], f\"{at}[$i]\")").mkString(", ")
    s"""

def _tuple$n[$ts]($ps) -> Decoder[tuple[$ts]]:
    def d(v: Any, at: str) -> tuple[$ts]:
        a = _array(v, at, $n)
        return ($items)
    return d
"""

  def apply(roots: List[Ty], tools: List[Tool[?]]): String =
    val all = structs(roots)
    val out = StringBuilder(s"# $made\n")
    out ++= prelude
    for n <- all.flatMap(_.fields().flatMap((_, t) => tuples(t))).distinct.sorted do out ++= "\n" ++= tuple(n)
    for Ty.Struct(name, fields) <- all do
      val fs = fields().map((f, t) => (f, ident(f, keywords, _ + "_"), t))
      val named = fs.filter(_._3 != Ty.Rest).map(_._1)
      val names = named.map("\"" + _ + "\"").mkString("(", ", ", if named.size == 1 then ",)" else ")")
      out ++= s"\n\n@dataclass\nclass $name:\n"
      out ++= docstring(Docs(name), "    ")
      if fs.isEmpty && Docs(name).isEmpty then out ++= "    pass\n"
      for (f, i, t) <- fs do out ++= s"    $i: ${ty(t)}\n" ++ docstring(Docs(name, f), "    ")
      out ++= s"\n    @staticmethod\n    def from_json(v: Any, at: str = \"$name\") -> $name:\n"
      out ++= "        o = _object(v, at)\n"
      if !fs.exists(_._3 == Ty.Rest) then out ++= s"        _only(o, $names, at)\n"
      out ++= s"        return $name(\n"
      for (f, i, t) <- fs do
        val value = t match
          case Ty.Rest   => s"{k: x for k, x in o.items() if k not in $names}"
          case Ty.Opt(_) => s"${decoder(t)}(o.get(\"$f\"), f\"{at}.$f\")"
          case _         => s"${decoder(t)}(_field(o, \"$f\", at), f\"{at}.$f\")"
        out ++= s"            $i=$value,\n"
      out ++= "        )\n"
      out ++= "\n    def to_json(self) -> dict[str, Any]:\n"
      // (in the order Rust's are: its fields, then the rest)
      val items = fs.map:
        case (_, i, Ty.Rest) => s"**self.$i"
        case (f, i, t)       => s"\"$f\": ${encode(t, s"self.$i")}"
      out ++= s"        return {${items.mkString(", ")}}\n"
    out ++= "\n\n# the programs with settings, and their settings' classes: local.toml's\n"
    out ++= "# tables, a table each, and no other\n"
    out ++= s"TOOLS: dict[str, type] = {\n${tools.map(t => s"    ${qq(t.name)}: ${t.struct.name},\n").mkString}}\n"
    out.toString

object JsonSchema:
  import J.*

  def integer(bits: Int): J =
    Obj(
      "type" -> Str("integer"),
      "minimum" -> Num(-BigInt(2).pow(bits - 1)),
      "maximum" -> Num(BigInt(2).pow(bits - 1) - 1)
    )

  def ty(t: Ty): J = t match
    case Ty.Bool    => Obj("type" -> Str("boolean"))
    case Ty.I32     => integer(32)
    case Ty.I64     => Obj("type" -> Str("integer")) // (its bounds past what a double holds exactly)
    case Ty.F64     => Obj("type" -> Str("number"))
    case Ty.Str     => Obj("type" -> Str("string"))
    case Ty.Rest    => sys.error("Rest: a case class's last field only")
    case Ty.Opt(t)  => Obj("anyOf" -> Arr(ty(t), Obj("type" -> Str("null"))))
    case Ty.Seq(t)  => Obj("type" -> Str("array"), "items" -> ty(t))
    case Ty.Dict(t) => Obj("type" -> Str("object"), "additionalProperties" -> ty(t))
    case Ty.Tup(ts) =>
      Obj(
        "type" -> Str("array"),
        "prefixItems" -> Arr(ts.map(ty)*),
        "items" -> Bool(false),
        "minItems" -> Num(ts.size),
        "maxItems" -> Num(ts.size)
      )
    case Ty.Struct(name, _) => Obj("$ref" -> Str(s"#/$$defs/$name"))

  def described(lines: List[String]): List[(String, J)] =
    if lines.isEmpty then Nil else List("description" -> Str(lines.mkString(" ")))

  // a case class, as an object: its fields by name, those not Options
  // required (none if `partial`: a table over another's, as local.toml's
  // are), and no others unless it has a Rest
  def struct(s: Ty.Struct, partial: Boolean = false, defaults: Map[String, J] = Map()): List[(String, J)] =
    val fs = s.fields()
    val named = fs.filter(_._2 != Ty.Rest)
    val required = if partial then Nil else named.collect { case (f, t) if !t.isInstanceOf[Ty.Opt] => Str(f) }
    List("title" -> Str(s.name)) ++ described(Docs(s.name)) ++ List(
      "type" -> Str("object"),
      "properties" -> Obj(
        named.map((f, t) => f -> ty(t).and(described(Docs(s.name, f)) ++ defaults.get(f).map("default" -> _)))*
      ),
      "required" -> Arr(required*),
      "additionalProperties" -> Bool(fs.exists(_._2 == Ty.Rest))
    )

  def header: List[(String, J)] =
    List("$schema" -> Str("https://json-schema.org/draft/2020-12/schema"), "$comment" -> Str(made))

  def defs(all: List[Ty.Struct]): List[(String, J)] =
    if all.isEmpty then Nil else List("$defs" -> Obj(all.map(d => d.name -> Obj(struct(d)*))*))

  // root's schema: it, and what it's made of in $defs
  def apply(root: Ty.Struct, defaults: Map[String, J] = Map()): String =
    Obj(header ++ struct(root, defaults = defaults) ++ defs(structs(List(root)).filter(_.name != root.name))*)
      .show() + "\n"

  // local.toml's: a table for each tool, its settings each over TOOL.toml's
  // (so none required); no other table (a misspelled one: refused)
  def local(tools: List[Tool[?]]): String =
    val roots = tools.map(_.struct.name).toSet
    Obj(
      header ++ List(
        "title" -> Str("local.toml"),
        "description" -> Str(
          "this directory's settings: a table for each tool, over its TOOL.toml (see tools/mconfig.py)"
        ),
        "type" -> Str("object"),
        "properties" -> Obj(tools.map(t => t.name -> Obj(struct(t.struct, partial = true, t.values)*))*),
        "additionalProperties" -> Bool(false)
      ) ++
        defs(structs(tools.map(_.struct)).filterNot(s => roots(s.name)))*
    ).show() + "\n"

// TOOL.toml: its settings, each with its default, and its description
// (the case class's, at the top)
object Toml:
  def key(k: String): String = if k.matches("[A-Za-z0-9_-]+") then k else qq(k)

  def value(j: J, at: String): String = j match
    case J.Str(s)                 => qq(s)
    case J.Num(n)                 => n.toString
    case J.Dbl(d) if d.isNaN      => "nan"
    case J.Dbl(d) if d.isInfinite => if d > 0 then "inf" else "-inf"
    case J.Dbl(d)                 => d.toString
    case J.Bool(b)                => b.toString
    case J.Null                   => sys.error(s"$at: None, which TOML can't say (a setting's default can't be)")
    case J.Arr(xs*)               => xs.zipWithIndex.map((x, i) => value(x, s"$at[$i]")).mkString("[", ", ", "]")
    case J.Obj(fs*)               => fs.map((k, v) => s"${key(k)} = ${value(v, s"$at.$k")}").mkString("{ ", ", ", " }")

  def comment(lines: List[String]): String = lines.map(l => if l.isEmpty then "#\n" else s"# $l\n").mkString

  def apply(tool: Tool[?]): String =
    val s = tool.struct
    val out = StringBuilder(comment(List(made, "")) + comment(Docs(s.name)))
    for (f, t) <- s.fields() if t != Ty.Rest do
      out ++= "\n" ++= comment(Docs(s.name, f)) ++= s"${key(f)} = ${value(tool.values(f), s"${tool.name}.$f")}\n"
    out.toString

// the bindings of `formats`, and of `tools`' settings, into OUT (args:
// [OUT], else .); the descriptions, from the sources in ./schema
def generate(args: Seq[String], formats: List[Generator[?]], tools: List[Tool[?]]): Unit =
  val out = Path.of(args.headOption.getOrElse("."))
  Docs.load(Path.of("schema"))
  val tys = formats.map(_.ty) ++ tools.map(_.struct)
  val schemas =
    formats.map(_.ty).collect { case s: Ty.Struct => s"schema/json/${s.name}.schema.json" -> JsonSchema(s) } ++
      tools.map(t => s"schema/json/${t.struct.name}.schema.json" -> JsonSchema(t.struct, t.values))
  val local = "schema/json/local.schema.json" -> JsonSchema.local(tools)
  val tomls = tools.map(t => t.path -> Toml(t))
  for (file, text) <- List(
      "src/formats.rs" -> Rust(tys, tools.map(_.name)),
      "tools/mformats.py" -> Python(tys, tools)
    ) ++ schemas ++ (local :: tomls)
  do
    val p = out.resolve(file)
    Files.createDirectories(p.getParent)
    Files.writeString(p, text)
  ruff(out.resolve("tools/mformats.py"))

// `py`, as `make format` leaves the Python: ruff's fixes (its imports
// sorted), and its format, by the source tree's ruff.toml (named: OUT may
// be outside the tree, where ruff wouldn't find it)
def ruff(py: Path): Unit =
  val config = Path.of("ruff.toml").toAbsolutePath.toString
  for args <- List(List("check", "--fix", "--quiet"), List("format", "--quiet")) do
    val cmd = ("ruff" :: args) ++ List("--config", config, py.toString)
    val status =
      try ProcessBuilder(cmd*).inheritIO().start().waitFor()
      catch case e: java.io.IOException => sys.error(s"${cmd.mkString(" ")}: ${e.getMessage} (make schema needs ruff)")
    if status != 0 then sys.error(s"${cmd.mkString(" ")}: exit $status")
