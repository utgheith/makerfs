// The models' build settings (scala-cli: `make model`), one place for all
// of them: the Scala version, and every warning it has, which fail the
// build. But one: an extension's context bound, `[T: Q]`, that one of its
// methods doesn't use. It's the DSL's own rule (only the types the model
// has), meant for every method, whether its evidence is used or not.
//> using scala 3.10.0
//> using options -Wall -deprecation -feature -unchecked -explain -Werror
//> using options "-Wconf:msg=unused implicit parameter in extension method:s"
