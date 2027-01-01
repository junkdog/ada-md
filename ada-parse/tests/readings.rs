//! ada's readings of each language, held as snapshots of its own (X-116): a test's text is lexed
//! a line at a time, each line from the state the one before left, and every span written out
//! with its text and its kind's scopes; the result must be the file of the test's name under
//! `tests/readings/`. A change to a reading shows as that file's diff, and is accepted by
//! rewriting the files and reviewing the diff:
//!
//! ```zsh
//! ADA_BLESS=1 cargo test -p ada-parse --test readings
//! ```
//!
//! No scanner is held to syntect (the user, 2026-11-09: "we don't want to rely on bat's quirks,
//! better to have something good ourselves, that we can rely on"): syntect's colors on bat's
//! grammars are a report, `examples/parity.rs`. Each scanner's own unit tests pin its readings
//! one by one, and the `tokens` fuzz target its invariants.

use ada_parse::{Lang, Span, State, lex};
use std::fmt::Write as _;

/// ada's readings of `text` in `lang`, against the snapshot `tests/readings/{name}.txt`.
fn readings(name: &str, lang: Lang, text: &str) {
    readings_of(name, lang, &[text]);
}

/// As [`readings`], for several blocks, each from a block's first state.
fn readings_of<S: AsRef<str>>(name: &str, lang: Lang, blocks: &[S]) {
    let mut out = format!("# {lang:?}: ada-parse/tests/readings.rs, {name}\n");
    for (b, block) in blocks.iter().enumerate() {
        if blocks.len() > 1 {
            let _ = writeln!(out, "\n## block {}", b + 1);
        }
        write_block(&mut out, lang, block.as_ref());
    }
    compare(name, &out);
}

/// Each line of `text` (a `\r` before its `\n` dropped), then each of its spans: the text it
/// covers and its kind's scopes. Bytes no span covers are plain and not written.
fn write_block(out: &mut String, lang: Lang, text: &str) {
    let mut state = State::default();
    let mut spans: Vec<Span> = Vec::new();
    for (n, line) in (1..).zip(text.split_inclusive('\n')) {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        lex(lang, line, &mut state, &mut spans);
        let _ = writeln!(out, "{n:>4} | {}", visible(line));
        for s in &spans {
            let scopes = lang.scopes(s.kind);
            let _ = writeln!(
                out,
                "       {:?} {}",
                &line[s.start as usize..s.end as usize],
                if scopes.is_empty() {
                    "-".to_owned()
                } else {
                    scopes.join(" ")
                }
            );
        }
    }
}

/// A line as written: control characters and a byte-order mark escaped, the rest as is.
fn visible(line: &str) -> String {
    let mut s = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\t' => s.push_str("\\t"),
            c if c.is_control() || c == '\u{feff}' => {
                let _ = write!(s, "\\u{{{:x}}}", u32::from(c));
            }
            c => s.push(c),
        }
    }
    s
}

/// `got` against the snapshot `name`, or written to it under `ADA_BLESS`.
fn compare(name: &str, got: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/readings")
        .join(format!("{name}.txt"));
    if std::env::var_os("ADA_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "no snapshot {}: ADA_BLESS=1 cargo test -p ada-parse --test readings",
            path.display()
        )
    });
    if want == got {
        return;
    }
    let (w, g): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
    let at = w
        .iter()
        .zip(&g)
        .position(|(a, b)| a != b)
        .unwrap_or(w.len().min(g.len()));
    let from = at.saturating_sub(4);
    let show = |lines: &[&str]| lines[from.min(lines.len())..(at + 6).min(lines.len())].join("\n");
    panic!(
        "{name}: ada's readings differ from {} at its line {}\n--- snapshot\n{}\n--- now\n{}\n\
         accept a change with ADA_BLESS=1 cargo test -p ada-parse --test readings, then review \
         the diff",
        path.display(),
        at + 1,
        show(&w),
        show(&g)
    );
}

/// JSON's readings (O-48): objects, arrays, every value, escapes good and bad, and the comments
/// JSONC allows.
#[test]
fn json() {
    let text = concat!(
        "{\n",
        "  \"name\": \"ada\", \"tab\":\t\"a\\tb \\\"q\\\" \\u00e9 \\x\",\n",
        "  \"n\" : [0, -12, 1.5, -0.25e+3, 1E9, true, false, null],\n",
        "  \"o\": {\"k\": [], \"e\": {}}, // note\n",
        "  /* a comment\n",
        "     over lines */ \"k\\\"ey\": \"//\" /* inline */\n",
        "}\n",
    );
    readings("json", Lang::Json, text);
}

/// Diff's readings (ADR-40): git's and unified headers, hunks, context, removed and added lines,
/// the context and normal formats, Perforce's header.
#[test]
fn diff() {
    let text = concat!(
        "diff --git a/src/x.rs b/src/x.rs\n",
        "Index: src/x.rs\n",
        "===================================================================\n",
        "--- a/src/x.rs\t2026-10-31\n",
        "+++ b/src/x.rs\n",
        "@@ -1,3 +1,4 @@ fn main() {\n",
        " context\n",
        "-removed\n",
        "+added\n",
        "@@  @@\n",
        "***************\n",
        "*** 1,5 ****\n",
        "! changed\n",
        "--- 1,5 ----\n",
        "12,15c12\n",
        "< old\n",
        "---\n",
        "> new\n",
        "==== //depot/a.c#3 - /home/a.c ====\n",
    );
    readings("diff", Lang::Diff, text);
}

/// INI's readings (ADR-40): comments, sections, keys and values, quoted keys and values, a comment
/// after a value's blank (X-112).
#[test]
fn ini() {
    let text = concat!(
        "; comment\n",
        "  # another\n",
        "[section] ; why\n",
        "[a]b]\n",
        "key = value ; note\n",
        "\"quoted key\" = 'quoted ; value' ; c\n",
        "  = x\n",
        "bare words\n",
        "\n",
        "deps =\n",
        "    a>=1 ; b  # c\n",
        "\n",
        "    d = e\n",
        "key: value\n",
    );
    readings("ini", Lang::Ini, text);
}

/// TOML's readings (ADR-40), TOML 1.1 as TOML reads it (X-020): tables, keys, every value and its
/// bad forms (`toml_scan.rs`'s tests pin the departures from bat's grammar: `truex` one bad value,
/// the blanks after a value no error).
#[test]
fn toml() {
    let text = concat!(
        "# comment\n",
        "[package]\n",
        "name = \"ada-md\" # why\n",
        "version.workspace = true\n",
        "\"quoted key\" = 'literal'\n",
        "[[bin]] # array of tables\n",
        "[ a . \"b\" . 'c' ]\n",
        "dates = [1979-05-27T07:32:00Z, 1979-05-27 07:32:00.999, 1979-05-27, 07:32:00]\n",
        "nums = [ +1, -0x_1, 0xdead_BEEF, 0o17, 0b101, 1_000, 3.14, -2e-3, 6.0E+2, inf, -nan, 01 ]\n",
        "odd = [ 0o0k, 0x1g, x0b1, 1a ]\n",
        "inline = { a = 1, b.c = \"x\\n\\q\", d = [ ] }\n",
        "multi = \"\"\"\n",
        "  a \\u00e9 b\n",
        "  \"\"\"\n",
        "lit = '''\n",
        "raw \\n'''\n",
        "nested = [\n",
        "  [1, 2], # c\n",
        "  { x = 1 },\n",
        "  \"s\",\n",
        "]\n",
        "bad = ]\n",
        "[]\n",
        "key\n",
        "= 1\n",
        "a = \"unterminated\n",
        "b = yes\n",
    );
    readings("toml", Lang::Toml, text);
}

/// XML's readings (ADR-40): the declaration, processing instructions, a doctype with its internal
/// subset, comments, CDATA, tags, attributes and references.
#[test]
fn xml() {
    let text = concat!(
        "<?xml version=\"1.0\" encoding='UTF-8'?>\n",
        "<?xml-stylesheet href=\"a.xsl\"?>\n",
        "<?php echo 1; ?>\n",
        "<!DOCTYPE note SYSTEM \"note.dtd\" [\n",
        "  <!ELEMENT note (to,from?,(a|b)*)>\n",
        "  <!ELEMENT br EMPTY>\n",
        "  <!ATTLIST note id ID #REQUIRED kind (x|y) \"x\" ref IDREFS #IMPLIED>\n",
        "  <!ENTITY % param \"value\">\n",
        "  <!ENTITY pic SYSTEM \"p.gif\" NDATA gif>\n",
        "  <!NOTATION gif PUBLIC \"image/gif\">\n",
        "  %param;\n",
        "  <!BOGUS x>\n",
        "]>\n",
        "<!doctype html>\n",
        "<ns:root xmlns:ns=\"urn:x\" a='1' b=bare c = \"&amp;&#65;&#x41;&bad\">\n",
        "  <!-- a comment -- with -- dashes -->\n",
        "  <![CDATA[ raw <text> ]]>\n",
        "  <item key=\"v\"/>text &lt; & more < x\n",
        "  <a:b:c d:e:f=\"1\" ?>\n",
        "  <bad$name 1x=\"2\" / >\n",
        "  <multi\n",
        "    attr=\"v\"\n",
        "  >\n",
        "</ns:root>\n",
        "<!-- open\n",
        "comment -->\n",
    );
    readings("xml", Lang::Xml, text);
}

/// YAML's readings (ADR-40): documents, keys, flow and block collections, anchors, aliases, tags,
/// scalars of every style, comments.
#[test]
fn yaml() {
    let text = concat!(
        "%YAML 1.2\n",
        "%TAG !e! tag:example.com,2000:app/\n",
        "%FOO bar baz # c\n",
        "---\n",
        "# a comment\n",
        "name: ada # trailing\n",
        "on: yes\n",
        "nums: [0b101, 0o17, 017, 019, -42, 0x_ff, 1:30, 1_000, .5, -1.5e+3, 1.2.3, .inf, -.Inf, .NaN, 1:30.5]\n",
        "misc: {a: ~, b: null, c: =, <<: *base, ? d : e}\n",
        "when: 2001-12-14t21:59:43.10-05:00\n",
        "day: 2002-12-14\n",
        "spaced: 2001-12-14 21:59:43.10 -5 # tz\n",
        "loose: 2001-1-2 3:04:05   \n",
        "anchor: &base !!map\n",
        "  key with spaces: value with: colon\n",
        "  \"quoted\": 'it''s'\n",
        "  - item\n",
        "  - \"esc \\n \\x41 \\q\"\n",
        "  -not a dash\n",
        "tagged: !<tag:x> v\n",
        "local: !e!thing v\n",
        "bad: &a[b *c]d !\n",
        "literal: |2-\n",
        "    indented\n",
        "\n",
        "   still\n",
        "  back\n",
        "folded: >\n",
        "  text\n",
        "  # not a comment\n",
        "next: x\n",
        "flow: [a, {b: c}, d: e, \"f\": g\n",
        "  , h]\n",
        "multi: \"line one\n",
        "  line two\\\n",
        "  end\"\n",
        "? complex\n",
        ": value\n",
        "...\n",
    );
    readings("yaml", Lang::Yaml, text);
}

/// Rust's readings (X-090's scanner, of ada's own): attributes, items and their generics, a
/// placeholder's width, `write!`'s first argument, `impl` names past `for`, strings of every kind,
/// closures, labels, turbofish, numbers, nested and doc comments, macros. Departures from bat's
/// grammar by design are pinned in ada-parse's `rust` tests (`types`, `tuple_fields`, `headers`).
#[test]
fn rust() {
    let text = concat!(
        "//! crate docs $x\n",
        "#![allow(dead_code)]\n",
        "#[derive(Debug, Clone)] #[cfg(not(feature = \"x\"))]\n",
        "pub(crate) struct S<'a, T: Sized> { pub a: &'a T, b: Vec<[u8; 4]> }\n",
        "struct Tuple(u32, Option<u8>);\n",
        "enum E { A(u8), B { x: i32 }, C = 3 }\n",
        "trait Tr { type Out; fn f(&self) -> Self::Out; }\n",
        "impl<'a, T> fmt::Display for S<'a, T> where T: Copy {\n",
        "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {\n",
        "        write!(f.out(), \"{:>8} {:10} {0:.2} {name:?} {{}}\", self.a)?;\n",
        "        println!(\"{:#?} {x:08x}\", 1u8);\n",
        "        let r = r##\"raw \"# still\"##; let b = b\"\\x00\\q\"; let c = ['\\n', b'a', '\\u{1F600}'];\n",
        "        let f = |x: u32, (a, b): (u8, u8)| -> u32 { x + 1 };\n",
        "        'outer: loop { break 'outer; }\n",
        "        let v: Vec<_> = xs.iter().map(|x| x * 2).collect::<Vec<_>>();\n",
        "        match self { Self::A if a >= 0x1F_u8 => 1.5e-3f64, _ => 0o17 as f64 + 0b1010 as f64 };\n",
        "        unsafe { *ptr = MAX_LEN << 2; std::mem::drop(x); }\n",
        "        /* block /* nested */ still */ /** doc\n",
        "          * star\n",
        "          */ x..=y; a != b && !c || d\n",
        "    }\n",
        "}\n",
        "macro_rules! m { ($x:expr, $($y:ident),*) => { $x + 1 }; }\n",
        "type Alias = fn(u8) -> u8;\n",
        "mod tests { use super::*; }\n",
        "const C_T: c_int = 0; static mut size_t: usize = 1.;\n",
        "fn g<T>(\n",
        "    a: impl Iterator<Item = u8>,\n",
        ") -> Box<dyn Fn() -> u8 + Send> where T: Default {}\n",
        "pub async fn h(k: &dyn for<'a> Fn(&'a u8) -> u8) -> impl Fn(u8) -> u8 + '_ {\n",
        "    let a = b.await?; spawn(async move { c.0.1.max(1.max(2)) }); rng.gen(); &raw const a;\n",
        "    assert_eq!(a, \"{b}\", \"{c:#010x} {:>w$.p$}\", d); assert!(a<b, \"{}\", c);\n",
        "    log::info!(target: \"{a}\", b = \"{b}\", \"{c:x?}\", d); anyhow::bail!(\"{a:<30}\");\n",
        "    let w: Words<4096, { text_len(&W) }, true> = proc(pure);\n",
        "}\n",
        "pub union U { a: u8, b: unsafe extern \"C\" fn(u8) -> u8 }\n",
        "unsafe extern \"C\" { safe fn abs(x: i32) -> i32; }\n",
    );
    readings("rust", Lang::Rust, text);
}

/// Kotlin's readings (X-130, a scanner of ada's own): a package and imports, classes, functions and
/// properties with their parameters, type parameters and types, accessors, statements, operators,
/// strings with templates and escapes, raw strings, comments. Kotlin's departures from bat's
/// grammar (`type` no keyword, nested braces and block comments, modifiers only where they modify,
/// accessors only where they can be, a receiver's type a type) are pinned in ada-parse's `kotlin`
/// tests.
#[test]
fn kotlin() {
    let text = concat!(
        "package sift.core.api // the api\n",
        "import kotlin.reflect.KClass as K\n",
        "import java.util.*\n",
        "/* block\n",
        "   comment */\n",
        "@Suppress(\"UNCHECKED_CAST\")\n",
        "data class Foo<T : Comparable<T>, out R>(val x: Int, var y: List<String> = listOf()) : Bar(x), Baz {\n",
        "    companion object { const val MAX = 0x1FL; private val e = 1.5e-3f }\n",
        "    override fun <R> map(f: (T) -> R, vararg n: Int): Map<String, R>? = TODO()\n",
        "    val name: String get() = \"x\"\n",
        "    var size: Int\n",
        "        get() { return field }\n",
        "        set(value) { field = value }\n",
        "    fun run() {\n",
        "        val s = \"a $x ${y.z} \\n\" + \"\"\"raw $w\n",
        "            still\"\"\".trimIndent() + 'c' + '\\t'\n",
        "        if (a?.b ?: 0 >= 1 && c is D || !e) return null else x++\n",
        "        while (i < n) y += i * 2 % 3 / 4 - 1\n",
        "        when (v) { is Int -> v; else -> throw IllegalStateException() }\n",
        "        try { a::class; Foo::bar } catch (e: Exception) { } finally { }\n",
        "        val lazyValue: String by lazy { \"v\" }; array[0] = 1\n",
        "    }\n",
        "    interface I { fun f(a: Array<Int>, b: IntArray): Unit }\n",
        "}\n",
        "enum class E { A, B; fun x() = A }\n",
        "sealed interface S\n",
        "object Single : Base() { suspend inline fun <reified T> t(): T? = null }\n",
        "val y = 1e10; val z = 100\n",
        // a string with `$`s before its quote has templates of as many (X-234)
        "val j = $$\"a $b $$c $${d}\" + $$\"\"\"{ \"$id\": 1,\n",
        "  \"$${e(\n",
        "  \"$f\")}\": $$$g }\"\"\"\n",
    );
    readings("kotlin", Lang::Kotlin, text);
}

/// Scala's readings (X-137, a scanner of ada's own): a package and imports, classes, objects,
/// traits with their parameters, type parameters and parents, defs, vals and vars, types,
/// patterns, lambdas (a block's typed parameter, `{ x: Int =>`, X-141), a self type, for
/// comprehensions, strings with interpolations, escapes and formats, comments with Scaladoc,
/// numbers, annotations with their meta scope, XML literals (a comment and an attribute's string
/// across lines, elements in a sequence), SQL and regexes in strings, and Scala 3's syntax.
/// Scala's departures from bat's grammar (`a<b` no XML, a `"` string ending with its line, Scala
/// 3's keywords, fewer braces' lambdas) are pinned in ada-parse's `scala` tests.
#[test]
fn scala() {
    let text = concat!(
        "package com.example.app // the app\n",
        "import scala.util.{Try, Success => S, _}\n",
        "import cats.syntax.all.*\n",
        "/** A thing.\n",
        "  * @param x the x, see {@link Other}\n",
        "  */\n",
        "@deprecated(\"use Bar\", since = \"1.0\")\n",
        "final case class Foo[F[_]: Monad, +A <: AnyRef](x: Int, y: String = \"\")(implicit ev: Ord[A])\n",
        "    extends Bar(x) with Baz {\n",
        "  private[this] lazy val (a, b) = (1, 2L)\n",
        "  var count: Long = 0x1FL\n",
        "  type Alias[T] = Map[String, T]\n",
        "  def +(that: Foo[F, A]): Foo[F, A] = ???\n",
        "  override def run(xs: List[Int], f: Int => Boolean): Unit = {\n",
        "    val s = s\"a $x ${xs.size + 1} \\n\" + f\"$y%.2f\" + raw\"\\d\" + \"\"\"raw $w\n",
        "      still\"\"\".stripMargin + 'c' + 'sym.name\n",
        "    for (i <- 1 to 10; j <- xs if j > i) yield i * j\n",
        "    xs.map { case (k, v) => k } .foldLeft(0)((acc, n) => acc + n)\n",
        "    x match {\n",
        "      case Some(v) if v > 0 => v\n",
        "      case e: Exception => throw e\n",
        "      case _ => 0\n",
        "    }\n",
        "    val q = sql\"SELECT * FROM t WHERE id = $id\"\n",
        "    val re = \"[a-z]+\\\\d\".r\n",
        "    val node = <p class=\"x\">{s} &amp; more</p>\n",
        "    val inc = xs.map { x: Int => x + 1 }\n",
        "    val seq = <a><!-- one\n",
        "      two --></a> <b c=\"d\n",
        "      e\"/>\n",
        "    if (a<b && c != d) return else ()\n",
        "  }\n",
        "}\n",
        "trait T { self: Foo[Int, String] =>\n",
        "}\n",
        "object Foo extends App:\n",
        "  given ord: Ordering[Foo[?, ?]] = Ordering.by(_.x)\n",
        "  extension (f: Foo[?, ?]) def twice: Int = f.x * 2\n",
        "  enum Color { case Red, Green }\n",
        "  xs.flatMap: x =>\n",
        "    if x > 0 then List(x) else Nil\n",
        "end Foo\n",
    );
    readings("scala", Lang::Scala, text);
}

/// Groovy's readings (X-135, a scanner of ada's own): a hashbang, `package`, `import` and `import
/// static` paths, annotations with keys, a class's head with `extends` and `implements`, an
/// interface's, an enum's and a trait's, fields, constructors and methods with modifiers, `<T>`,
/// result types, parameters with defaults and `throws`, a head carried to the next line's `{`,
/// GStrings with `$name.a` and `${…}` (its plain text the string's), triple-quoted, slashy and
/// dollar-slashy strings, a slashy string against division, closures, map keys and labels,
/// ternaries, `case` and `assert` with their `:`, calls' punctuation, qualified class names and
/// `env.X`'s constant, Groovy's numbers, Groovydoc, SQL in groovy.sql.Sql's calls (a GString's
/// `${…}` a parameter), regexes after `~`, `=~` and in `Pattern.compile(`. The departures from
/// bat's grammar are pinned in ada-parse's `groovy` tests.
#[test]
fn groovy() {
    let text = concat!(
        "#!/usr/bin/env groovy\n",
        "package com.example.app\n",
        "import static org.junit.Assert.assertTrue\n",
        "import groovy.sql.Sql\n",
        "@Grab(group = 'org.foo', module = 'bar', version = '1.0')\n",
        "/**\n",
        " * A greeter, {@code new Greeter()}; see {@link Foo#bar}.\n",
        " * @param name the <b>name</b>\n",
        " */\n",
        "@CompileStatic\n",
        "class Greeter extends Base implements Named, Serializable {\n",
        "    private static final int MAX_SIZE = 1_000\n",
        "    String name\n",
        "    Greeter(String name) { this.name = name }\n",
        "    public <T> List<T> pick(Map opts = [:], T... items)\n",
        "        throws IOException\n",
        "    {\n",
        "        def x = 10 / 2 / 5\n",
        "        def r = items.findAll { it =~ /^a+\\d$/ }\n",
        "        println \"Hi ${name.toUpperCase()}, $name.size of ${items.size() + 1}\"\n",
        "        def t = x > 1 ? 'big' : \"small\"\n",
        "        assert t : 'message'\n",
        "        switch (x) {\n",
        "            case ~/[0-9]+/: break\n",
        "            default: return null\n",
        "        }\n",
        "        return r as List<T>\n",
        "    }\n",
        "}\n",
        "interface Named { String getName() }\n",
        "enum Color { RED, GREEN }\n",
        "trait Loud { def shout() { name.toUpperCase() } }\n",
        "def sql = Sql.newInstance(url, user, pass)\n",
        "sql.eachRow(\"SELECT id, name FROM users WHERE age > ${age}\") { row -> println row.name }\n",
        "sql.execute '''\n",
        "    DELETE FROM users -- all of them\n",
        "'''\n",
        "def p = java.util.regex.Pattern.compile(\"(\\\\w+)@(\\\\w+)\")\n",
        "def s = $/dollar ${p} slashy $$ /$\n",
        "def v = 0x1F + 1.5e3 + 10L + 1.0G - 0b101\n",
        "node('linux') {\n",
        "    stage('Build') { sh \"echo ${env.BUILD_ID}\" }\n",
        "    given: def m = [a: 1, (k): 2]\n",
        "}\n",
    );
    readings("groovy", Lang::Groovy, text);
}

/// Dart's readings (X-169, a scanner of ada's own): a hashbang, `library`, `import` with `as`,
/// `show`, `hide` and a condition, `part of`, `///` dartdoc with references, code and a fence,
/// `/** … */` with its own, nested block comments, annotations, Dart 3's class modifiers,
/// `extension type`, `mixin … on`, `late`, `required`, `static` before a record's type,
/// getters and setters, `operator`, factories, a generic call against a comparison, cascades
/// and null-aware operators, a switch expression's arms and a guard's `when` (mockito's
/// `when(` a call), `async*` and `yield*`, strings of every quote with escapes, `$name` and
/// `${…}` (braces and strings in it, a triple-quoted one across lines), raw strings, a `'…'`
/// string left open at its line's end, symbols, numbers with `_`, built-in identifiers as
/// names, SQL in sqflite's and drift's calls (adjacent strings, an interpolation), regexes in
/// `RegExp(`. The departures from bat's grammar are pinned in ada-parse's `dart` tests.
#[test]
fn dart() {
    let text = concat!(
        "#!/usr/bin/env dart\n",
        "library app;\n",
        "import 'package:sqflite/sqflite.dart' as sql show Database hide Batch;\n",
        "import 'stub.dart' if (dart.library.io) 'io.dart';\n",
        "part of 'main.dart';\n",
        "/// A shape, see [Circle.area] and `area()`:\n",
        "/// ```dart\n",
        "/// final s = Square(2);\n",
        "/// ```\n",
        "/* outer /* nested */ still */\n",
        "/**\n",
        " * Old style [ref] and `code`.\n",
        " *     indented code\n",
        " */\n",
        "@immutable\n",
        "sealed class Shape { const Shape(); double get area; }\n",
        "final class Square extends Shape with Named implements Comparable<Square> {\n",
        "  Square(this.side, {required this.name, super.key});\n",
        "  late final double side;\n",
        "  static (int, int) pair() => (1, 2);\n",
        "  @override double get area => side * side;\n",
        "  set scale(double f) { side *= f; }\n",
        "  bool operator ==(Object o) => o is Square && o.side == side;\n",
        "  factory Square.unit() => Square(1);\n",
        "}\n",
        "extension type Id(int v) {}\n",
        "mixin Named on Object { String get name; }\n",
        "Stream<int> count(int n) async* { for (var i = 0; i < n; i++) yield i; }\n",
        "Future<void> main() async {\n",
        "  final xs = <int>[1_000, 0xFF, .5e-3]..add(1)..sort();\n",
        "  final first = xs.cast<num>().first, ok = a<b && c>d;\n",
        "  var label = switch (shape) { Square s when s.side > 1 => 'big', _ => 'small' };\n",
        "  when(mock.fetch()).thenReturn(null);\n",
        "  print('Hi $name, ${xs.map((e) { return '<$e>'; }).join(\", \")} \\u{1F600}\\x41');\n",
        "  final raw = r'C:\\path\\$notInterpolated';\n",
        "  final open = 'left open\n",
        "  final multi = '''\n",
        "    ${user?.name ?? 'anon'} wrote\n",
        "  ''';\n",
        "  final sym = #foo.bar; final set = {1}; x.set(1); f(type: t, sync: true);\n",
        "  await db.rawQuery(\n",
        "    'SELECT * FROM $table '\n",
        "    'WHERE id = ?', [id]);\n",
        "  await customStatement('''DELETE FROM ${t.name} -- all''');\n",
        "  final re = RegExp(r'^(\\d+)\\.(?<frac>\\d*)$', caseSensitive: false);\n",
        "  try { await io(); } on FormatException catch (e) { rethrow; }\n",
        "}\n",
    );
    readings("dart", Lang::Dart, text);
}

/// Perl's readings (X-170, a scanner of ada's own): a hashbang, `use` statements (versions,
/// import lists, `use constant` across lines), a package with a version and a block, subs with
/// signatures, a prototype and attributes, `/` as a divide and a regex by what came before, `//`,
/// quote-like operators on any delimiter (nesting brackets, across lines, `s{…}{…}` with a
/// comment between, `tr`, flags, `s///e`'s code), interpolation in strings (subscripts, `->`
/// chains, `${…}`, `@{[…]}`, `$@`), placeholders, here-documents (`<<~`, two on a line, a
/// quoted label, SQL's and HTML's), SQL in DBI's calls, regexes in Perl's dialect with `/x`
/// comments, special variables, dereferences and postfix ones, labels, `format`, POD with
/// formatting codes across lines, `__END__`'s text. The departures from bat's grammar are
/// pinned in ada-parse's `perl` tests.
#[test]
fn perl() {
    let text = concat!(
        "#!/usr/bin/env perl\n",
        "use strict;\n",
        "use v5.36;\n",
        "use List::Util qw(first max);\n",
        "use constant {\n",
        "    PI   => 4 * atan2(1, 1),\n",
        "    DEBUG => $ENV{DEBUG} // 0,\n",
        "};\n",
        "package My::Shape 1.02 {\n",
        "    sub new ($class, %args) { return bless { %args }, $class }\n",
        "    sub area :lvalue ($self) { $self->{w} * $self->{h} / 2 }\n",
        "    sub legacy($$;@) { my ($a, $b, @rest) = @_; $a <=> $b }\n",
        "}\n",
        "my @lines = grep { !/^\\s*#/ } <STDIN>;\n",
        "my $half = PI / 2; my $n = shift // 10; $n /= 2;\n",
        "my %h = (q => 1, s => 2, y => 3); $h{s}{y} = $h{q} + 1;\n",
        "my @w = qw(alpha beta\n",
        "           gamma);\n",
        "(my $t = $s) =~ s{(\\d+)}  # the digits\n",
        "    {$1 * 2}ge;\n",
        "$t =~ tr/a-z/A-Z/; my $c = $t =~ y/A//;\n",
        "my $re = qr{\n",
        "    ^ (?<name> [A-Za-z_]\\w* )   # a name\n",
        "    \\s* = \\s* (\\S+) $\n",
        "}x;\n",
        "printf \"%-10s %5.2f %%\\n\", $name, $value;\n",
        "print \"Hi $user->{name}, item $items[0] of @{[ scalar @items ]}: ${\\ $obj->count } $@\\n\";\n",
        "print 'It\\'s literal $not \\n', \"\\x{263A}\\N{U+263A}\\t\\e\";\n",
        "print <<~EOT, <<'RAW';\n",
        "    Dear $name,\n",
        "    EOT\n",
        "No $interpolation here\n",
        "RAW\n",
        "my $sth = $dbh->prepare(\"SELECT id, name FROM users WHERE age > ?\");\n",
        "$dbh->do(<<SQL);\n",
        "UPDATE users SET seen = NOW() -- touch\n",
        "SQL\n",
        "my $html = <<HTML;\n",
        "<p>$name</p>\n",
        "HTML\n",
        "my @l = $r->@*; my $last = $#{$r}; local $_ = ${^MATCH}; our @ISA = ('Base');\n",
        "LINE: while (my $line = <$fh>) { next LINE if $line =~ m#^\\##; last }\n",
        "open(my $fh, '<', $file) or die \"Can't open $file: $!\";\n",
        "print STDERR -e $file ? 'yes' : 'no', \"\\n\" if defined &main::foo;\n",
        "require q(./it's.pl); require shift; require Foo::Bar;\n",
        "format STDOUT =\n",
        "@<<<<<<< @>>>>>\n",
        "$name,   $value\n",
        ".\n",
        "=head1 NAME\n",
        "\n",
        "My::Shape - B<shapes> with C<< $s->area >> and I<a wrapped\n",
        "code> E<gt> L<perlpod>\n",
        "\n",
        "    verbatim B<code>\n",
        "\n",
        "=cut\n",
        "1;\n",
        "__END__\n",
        "data, not code: / ' \"\n",
    );
    readings("perl", Lang::Perl, text);
}

/// R's readings (X-172, a scanner of ada's own): a hashbang, a section's comment and a rule,
/// roxygen's tags and the names they document, definitions (under a backticked and a quoted name,
/// `=`, a lambda), parameters and arguments' names (in brackets too), numbers, names that start
/// with a keyword, members, operators of any name, pipes and `=>`, a call of a call, packages' functions,
/// strings with escapes and over lines, raw strings on each bracket, regexes in base's calls
/// (TRE's, Perl's, none with `fixed`) and stringr's after a pipe, SQL in DBI's over lines, a
/// guest's code as R's string (X-197: the spans' reading; its runs are in the unit tests). The
/// departures from bat's grammar are pinned in ada-parse's `r` tests.
#[test]
fn r() {
    let text = concat!(
        "#!/usr/bin/env Rscript\n",
        "# Load data ----\n",
        "## a comment, and a rule\n",
        "##########\n",
        "#' Title of a thing@host\n",
        "#'\n",
        "#' @param x,y The values, `@param` quoted.\n",
        "#' @param ... Passed on to [foo()].\n",
        "#' @return A list.\n",
        "#' @export\n",
        "area <- function(x, y = c(1, 2L), ..., `a b` = \"q\") {\n",
        "  if (is.null(x) || !length(y)) return(NULL) else x[[\"w\"]] * x$h\n",
        "}\n",
        "`[.shape` <- function (x, i, drop = TRUE) NextMethod()\n",
        "\"names<-.shape\" = function(x, value) x\n",
        "sq = \\(n) n^2\n",
        "half <<- 0.5; 1e-3 -> tiny; 0x1FL; 0x1.8p3; 2i; 1e5L; .5\n",
        "next.new.TA <- in.chunk; x$next.one; obj@slot$list(1)\n",
        "for (i in seq_len(10)) { if (i %% 2 == 0) next; break }\n",
        "while (TRUE) repeat break\n",
        "df |> dplyr::filter(a >= 1, b != \"x\") %>% stats::lag(k = 1)\n",
        "x %||% NULL; a %in% b; m %*% n; a %my op% b; y ~ x + (1 | g) - 1\n",
        "dt[order(a), .(total = sum(b)), by = id][[1]]\n",
        "f(x)(y = 2); l[[i[1]]]; base:::c(1); été(NA_character_)\n",
        "df |> x => f(x, z = x)\n",
        "s <- \"tab\\t q\\\" \\x41 \\U{1F600} \\101 over\n",
        "  lines\"; t <- 'it\\'s'\n",
        "r <- r\"(C:\\dir \"quoted\")\"; r <- R'--[a ]-' b]--'; r <- r\"|bar|\"\n",
        "r <- r\"---(over\n",
        "lines )\" still)---\"\n",
        "grepl(\"^(?:a|b)[[:alpha:]\\\\d]+\\\\.R$\", x)\n",
        "gsub(\"(?<=a)\\\\s*\", \"\\\\1.\", x, perl = TRUE)\n",
        "sub(\"a.b\", \"^\", x, fixed = TRUE); strsplit(x, split = \"[,;]\")\n",
        "x %>%\n",
        "  stringr::str_replace_all(c(\"^a+\" = \"b+\", \"\\\\d{2,}$\" = \"\"))\n",
        "list.files(\"a.b\", pattern = paste0(\"^\", p, \"\\\\.csv$\"))\n",
        "dbGetQuery(con, \"SELECT id, 'x' FROM users\n",
        "  WHERE age > ? -- adults\n",
        "  ORDER BY name\", params = list(\"SELECT\"))\n",
        "DBI::dbExecute(conn = con, r\"(DELETE FROM t WHERE a = \"b\")\")\n",
        "tbl |> mutate(n = sql(\"count(*)\"))\n",
        "tags$style(HTML(\"a { color: \\\"red\\\";\n",
        "}\"), type = \"text/css\")\n",
        "?help\n",
    );
    readings("r", Lang::R, text);
}

/// Zig's readings (X-173, a scanner of ada's own): docs and comments, imports and aliases, error
/// sets, containers and their fields (a primitive's name among them), types in fields, parameters
/// and results, primitives anywhere, signatures across lines, captures, labels and labeled
/// switches, enum literals and declaration literals, a chain over lines, operators by the longest
/// match, numbers, escapes, format strings' placeholders by the call and by the arguments after
/// them, SQL in a driver's calls, inline assembly, what left the language and what is new in it,
/// a string open at its line's end. The departures from bat's grammar are pinned in ada-parse's
/// `zig` tests.
#[test]
fn zig() {
    let text = concat!(
        "//! A module's doc, for the whole file.\n",
        "const std = @import(\"std\");\n",
        "const Allocator = std.mem.Allocator;\n",
        "pub const Error = error{ OutOfMemory, Closed } || std.Io.Reader.Error;\n",
        "\n",
        "/// A point; `x` first.\n",
        "//// not a doc\n",
        "pub const Point = extern struct {\n",
        "    x: f32 = 0,\n",
        "    y: ?*align(4) const Elem = null, // a comment\n",
        "    type: [N:0]u8,\n",
        "    comptime flag: bool = true,\n",
        "\n",
        "    const Self = @This();\n",
        "    pub const origin: Point = .{ .x = 0.0, .y = null };\n",
        "\n",
        "    pub fn init(self: *Self, comptime T: type, items: []const T) !Self {\n",
        "        var sum: T = 0;\n",
        "        for (items, 0..) |item, i| sum += item * @as(T, @intCast(i));\n",
        "        errdefer |err| std.log.err(\"{s}: {t}\", .{ @src().fn_name, err });\n",
        "        return .{ .x = @floatFromInt(sum) };\n",
        "    }\n",
        "};\n",
        "const Kind = enum(u8) { red, green = 0x1F, @\"or\", _ };\n",
        "const Value = union(Kind) { red: void, green: i64 };\n",
        "const Pair = struct { u32, Point };\n",
        "const Regs = bitpack struct(u16) { lo: u8, hi: u8 };\n",
        "extern \"c\" fn puts(s: [*:0]const u8, ...) callconv(.c) c_int;\n",
        "fn List(comptime T: type) type {\n",
        "    return struct { head: std.AutoHashMap(u32, std.ArrayList(T)), cb: *const fn (T, usize) anyerror!void };\n",
        "}\n",
        "fn long(\n",
        "    a: u32,\n",
        "    noalias b: anytype,\n",
        ") align(16) error{Bad}!@TypeOf(b) {\n",
        "    const n, var m: u64 = .{ 1_000, 0b1010 };\n",
        "    outer: while (m > n) : (m -%= 1) {\n",
        "        if (a == 3 and b != 'x' or !c) continue :outer else break;\n",
        "    }\n",
        "    const v = blk: {\n",
        "        break :blk switch (a) {\n",
        "            0...9, 'a' => .digit,\n",
        "            .red, .green => |tag| @tagName(tag),\n",
        "            else => unreachable,\n",
        "        };\n",
        "    };\n",
        "    sw: switch (v) { .digit => continue :sw .red, else => {} }\n",
        "    _ = m +| 1 <<| 2; m *%= 3; m ^= ~n; m >>= 0x1.8p-3;\n",
        "    const s = \"tab\\t q\\\" \\x41 \\u{1F600} \\q\" ++ [_]u8{ '\\n', '要' } ** 2;\n",
        "    return std.heap.page_allocator\n",
        "        .create(Point).*.y.?.len orelse error.Bad;\n",
        "}\n",
        "test \"prints {d}\" {\n",
        "    std.debug.print(\"{} {d:0>2} {[name]s:<10} {{}} { no }\\n\", .{a});\n",
        "    try w.print(\n",
        "        \\\\const {s} = \"\\n\";\n",
        "        \\\\  {{ {d} }}\n",
        "    , .{ name, 1 });\n",
        "    try shell.run(\"git commit {s}\", .{m});\n",
        "    var row = try db.row(\n",
        "        \\\\SELECT id, 'a' FROM users -- all\n",
        "        \\\\WHERE age > ?1\n",
        "    , .{18});\n",
        "    try db.exec(\"UPDATE t SET a = \\\"b\\\"\", .{});\n",
        "}\n",
        "comptime {\n",
        "    asm volatile (\"syscall\"\n",
        "        : [ret] \"={rax}\" (-> usize),\n",
        "        : [n] \"{rax}\" (n),\n",
        "        : .{ .rcx = true });\n",
        "}\n",
        "usingnamespace foo; const f = async g(); io.async(h, .{}); const open = \"open\n",
        "const after = MAX_LEN;\n",
    );
    readings("zig", Lang::Zig, text);
}

/// Protocol Buffers' schemas' readings (X-199, a scanner of ada's own): a file's head and its
/// edition, options' dotted names with extensions' in them, comments, `export` and `local`,
/// reserved and extension ranges, fields named as keywords, types by their place (a package's
/// parts, a name over lines, a map's, one named `map`), oneofs, groups, enums, extensions,
/// services and their methods, the text format in an option's value, escapes, a validation rule's
/// regex and a resource's pattern that is none, a string open at its line's end. The departures
/// from bat's grammar are pinned in ada-parse's `proto` tests.
#[test]
fn proto() {
    let text = concat!(
        "// Schemas' head; a comment's mark apart.\n",
        "edition = \"2024\";\n",
        "package foo.bar.v1;\n",
        "import public \"a/b.proto\";\n",
        "import option 'c.proto';\n",
        "option java_package = \"com.example\" \".foo\";\n",
        "option features.(pb.cpp).string_type = VIEW;\n",
        "option optimize_for = SPEED;\n",
        "\n",
        "/* A message,\n",
        " * over lines. */\n",
        "export message Point {\n",
        "  reserved 2, 15, 9 to 11, 100 to max;\n",
        "  reserved \"foo\", 'bar';\n",
        "  reserved baz, message;\n",
        "  extensions 100 to 199 [\n",
        "    declaration = { number: 100 full_name: \".foo.ext\" type: \"int32\" repeated: true },\n",
        "    verification = DECLARATION\n",
        "  ];\n",
        "  option (my.opt) = true;\n",
        "  optional string message = 1 [deprecated = true, (x.y).z = -1.5e3, default = \"v\\n\\x41\\101\\q\"];\n",
        "  repeated .google.protobuf.Any option = 0x10;\n",
        "  stringValue s = 4 [json_name = \"S\", features.utf8_validation = NONE];\n",
        "  map<string, foo.Outer.Inner> to = 5;\n",
        "  google.ads.OuterEnum\n",
        "      .Inner long_one = 6;\n",
        "  map map = 7; export local = 8;\n",
        "  oneof pick {\n",
        "    option (o) = { a: 1 };\n",
        "    sfixed64 a = 9;\n",
        "    group Old = 10 { required bytes b = 1; }\n",
        "  }\n",
        "  optional group Result = 11 [lazy = true] { optional float f = 1 [default = -inf]; }\n",
        "  local enum Kind { option allow_alias = true; reserved 4; RED = 0; LOW = -1; ALL = 0xfF [(o) = \"x\"]; }\n",
        "  message Inner {}\n",
        "}\n",
        "extend google.protobuf.FieldOptions { optional bool mine = 50000; }\n",
        "service Points {\n",
        "  option (svc) = MODE;\n",
        "  rpc Get(stream Point) returns (stream .foo.Bar) {\n",
        "    option (google.api.http) = {\n",
        "      get: \"/v1/{name=points/*}\"\n",
        "      additional_bindings { post: \"/v2\" body: \"*\" }, // a comment\n",
        "      list: [1, -2.5, \"s\", True, RED], angles < k: nan >; [foo.ext]: 1\n",
        "      [type.googleapis.com/foo.Bar] { x: .5 }\n",
        "    };\n",
        "  }\n",
        "  rpc Put (Point)\n",
        "    returns (Point);\n",
        "}\n",
        "message Rules {\n",
        "  string id = 1 [(buf.validate.field).string.pattern = \"^[a-z]\\\\d{2,}(?:x|y)*$\"];\n",
        "  string name = 2 [(validate.rules).string = { min_len: 1, pattern: '^\\\\w+' }];\n",
        "  option (google.api.resource) = { type: \"t\" pattern: \"projects/{project}\" };\n",
        "}\n",
        "option open = \"open\n",
        "message After {}\n",
    );
    readings("proto", Lang::Protobuf, text);
}

/// The text format's readings (X-199): comments, adjacent strings, numbers, values, fields named
/// as keywords, both brackets of a message, lists, extensions' and types' names, numbers as
/// fields, TensorFlow's here-documents, a string open at its line's end.
#[test]
fn textproto() {
    let text = concat!(
        "# proto-file: foo.proto\n",
        "# proto-message: Point\n",
        "name: \"x\" 'y'\n",
        "  \"more\\n\\q\\303\\251\"\n",
        "value: 1.5f count: -3 hex: 0x1F oct: 017 low: -inf ok: true f: f kind: RED_X\n",
        "message { option: 1; enum: 2, }\n",
        "angles < reserved: 3 > angles: < to: 1 >\n",
        "list: [1, 2, \"s\", BLUE] list [{ a: 1 }, < b: 2 >] next: nan\n",
        "[foo.bar.ext]: 5\n",
        "[ type.googleapis.com/foo.Bar ] { x: 1e-06 }\n",
        "1: 5 // not a comment\n",
        "description: <<END\n",
        "Given `x`, \"returns\" a { tensor }.\n",
        " END\n",
        "END\n",
        "open: \"open\n",
        "after: 1\n",
    );
    readings("textproto", Lang::TextProto, text);
}

/// Vue's readings (X-198): the blocks by their `lang` (a tool's and one no lexer reads plain), a
/// script's type parameters, directives and what their values hold, mustaches on a line and over
/// some, entities, a `style`'s CSS, text that only looks like a tag or an expression.
#[test]
fn vue() {
    let text = concat!(
        "<!-- a comment -->\n",
        "<script setup lang=\"ts\" generic=\"T extends string | number, U\">\n",
        "import { ref } from 'vue'\n",
        "const { a = false, b = f() } = defineProps<{ items: T[] }>()\n",
        "const c = { d: 1 } satisfies U\n",
        "</script>\n",
        "\n",
        "<template>\n",
        "  <div id=\"app\" class=\"a b\" :class=\"{ on, 'x': n > 1 }\" @click.prevent=\"go($event); n = 1\">\n",
        "    Hello {{ name.toUpperCase() }} &amp; {{ a ? 'b' : `c${d}` }} }} { done }\n",
        "    <li v-for=\"(item, i) of items\" :key=\"item.id\" v-if='i < 3'>{{ item as T }}</li>\n",
        "    <my-comp v-model:title.trim=\"title\" #default=\"{ row }\" disabled style=\"color: red; top: 1px\" />\n",
        "    <MyComp v-else-if=\"x\" v-slot:head=\"slotProps\" :[key]=\"v\"></MyComp>\n",
        "    <p>{{\n",
        "      multi\n",
        "        .line()\n",
        "    }} after <!doctype html> &#x1F; &no 1 < 2</p>\n",
        "    <p :style=\"{\n",
        "      color: 'red',\n",
        "    }\" title=\"{{ x }} &lt; y\" data-a=b>t</p>\n",
        "    <template #foo>inner</template>\n",
        "  </div>\n",
        "</template>\n",
        "\n",
        "<style scoped lang=\"scss\">\n",
        "$c: red;\n",
        ".a { &:hover { color: $c; } } // d\n",
        "</style>\n",
        "<style>.b { color: blue }</style>\n",
        "<style lang=\"less\">\n",
        "@a: 1px;\n",
        "</style>\n",
        "<i18n>\n",
        "{ \"a\": \"<b>{{ c }}</b>\" }\n",
        "</i18n>\n",
        "<script>export default { name: 'x' }</script>\n",
    );
    readings("vue", Lang::Vue, text);
}

/// Svelte's readings (X-198): its scripts, runes, every block's tag, an `{#each}`'s own `as` after
/// TypeScript's, a snippet's parameters, expressions in text, tags, values and a `style`'s CSS,
/// directives, comments in a tag.
#[test]
fn svelte() {
    let text = concat!(
        "<script lang=\"ts\" module generics=\"T extends { id: string }\">\n",
        "  export const a: T = 1;\n",
        "</script>\n",
        "<script>\n",
        "  let { x = false, ...rest } = $props();\n",
        "  let count = $state(0);\n",
        "  export { x as class };\n",
        "  let y;\n",
        "</script>\n",
        "\n",
        "<svelte:head><title>{x}</title></svelte:head>\n",
        "{#if count > 1 && \"}\" !== x}\n",
        "  <p class=\"a {count ? 'b' : 'c'} d\" {x} {...rest} on:click|once={() => go({ a: 1 })}>{count} &nbsp;</p>\n",
        "{:else if x}\n",
        "  <Foo.Bar bind:value class:active={on} use:action={p} style:color=\"red\" --c=\"red\" a:b />\n",
        "{:else}\n",
        "  no\n",
        "{/if}\n",
        "{#each items as item, i (item.id)}{item}{:else}none{/each}\n",
        "{#each [\n",
        "  a as string,\n",
        "] as { id, name = 'x' }}{id}{/each}\n",
        "{#await import('./x') then { default: C }}<C/>{:catch e}{e}{/await}\n",
        "{#snippet row<U>(a: string, { b } = {}, c = 1)}{a}{/snippet}\n",
        "{@render row('x', y)} {@html `<b>${raw}</b>`} {@const z = x * 2} {@debug x} {#key v}k{/key}\n",
        "{/* a comment */ a} { /re}/.test(b) } &amp;\n",
        "<input style=\"color: {c}; top: 1px\" value={v} name=foo{v}bar // note\n",
        "  /* c\n",
        "  d */ type=\"text\" {@attach tip}>\n",
        "<button onclick={() => {\n",
        "  count += 1;\n",
        "}}>b</button>\n",
        "<!-- over\n",
        "  {lines} -->\n",
        "\n",
        "<style lang=\"postcss\">\n",
        "  p { color: red; } /* <p> */\n",
        "</style>\n",
    );
    readings("svelte", Lang::Svelte, text);
}

/// HTTP's readings (X-200, a scanner of ada's own): IntelliJ's and VS Code's dialect (titles,
/// directives, variables, imports, scripts before and after a request, files read and written),
/// requests with and without a version, over lines and by any method, targets' paths,
/// placeholders, queries and escapes, statuses by class, headers' parameters, numbers, dates and
/// folded values, bodies by `Content-Type` and by their first line, variables among JSON's and
/// XML's tokens, a multipart's parts, GraphQL's query and its variables, a message in a message,
/// HTTP/2's pseudo-headers, a body without a blank line before it. The departures from bat's grammar
/// are pinned in ada-parse's `http` tests.
#[test]
fn http() {
    let text = concat!(
        "\u{feff}### Log in, keep the token\n",
        "# @name login\n",
        "// @no-redirect\n",
        "# A comment.\n",
        "@host = https://api.example.com:8443\n",
        "@id={{$random.uuid}}\n",
        "import ../shared.http\n",
        "run #login\n",
        "< {% request.variables.set(\"n\", \"1\"); %}\n",
        "POST {{host}}/v1/{tenant}/<name>/:kind?page=2&q=a%20b c&t={{id}}#top HTTP/1.1\n",
        "# among headers\n",
        "Content-Type: application/json; charset=utf-8\n",
        "Content-Length: 348\n",
        "Authorization: Bearer {{token}}\n",
        "Proxy-Authorization: Basic dXNlcg==\n",
        "Cookie: a=b; c=12; d=\"x; y\"\n",
        "Date: Wed, 21 Oct 2015 07:28:00 GMT\n",
        "Link: <https://example.com/2>; rel=\"next\", <{id}>\n",
        "X-Folded: one,\n",
        "  two=2\n",
        "\n",
        "{\n",
        "  \"id\": {{id}}, \"name\": \"n-{{name}}\\n\",\n",
        "  \"ok\": [true, -1.5e3]\n",
        "}\n",
        "\n",
        "> {%\n",
        "  client.test(\"ok\", () => client.assert(response.status === 200));\n",
        "  const token: string = `${response.body.token}`;\n",
        "%}\n",
        ">>! ./out.json\n",
        "<> 2026-12-17.200.json\n",
        "\n",
        "HTTP/1.1 200 OK\n",
        "content-type: text/html\n",
        "\n",
        "<!doctype html>\n",
        "<p class=\"a\">hi</p><script>let a = 1;</script>\n",
        "\n",
        "HTTP/2 404 Not Found\n",
        "HTTP/1.1 503 Service Unavailable\n",
        "201 Created\n",
        "\n",
        "### \n",
        "GET https://example.com\n",
        "    /api\n",
        "    ?a=1\n",
        "    &b=2\n",
        "Accept: */*\n",
        "PROPFIND /dav HTTP/1.1\n",
        "Depth: 1\n",
        "\n",
        "<?xml version=\"1.0\"?>\n",
        "<a b=\"{{c}}\">{{d}}</a>\n",
        "###\n",
        "POST https://example.com/upload\n",
        "Content-Type: multipart/mixed; boundary=b\n",
        "\n",
        "--b\n",
        "Content-Disposition: form-data; name=\"file\"; filename=\"a.png\"\n",
        "\n",
        "< ./a.png\n",
        "--b\n",
        "Content-Type: application/http\n",
        "\n",
        "GET /nested HTTP/1.1\n",
        "\n",
        "--b--\n",
        "\n",
        "> ./handler.js\n",
        "###\n",
        "GRAPHQL {{host}}/graphql\n",
        "\n",
        "query ($n: String!) {\n",
        "  user(name: $n) { id }\n",
        "}\n",
        "\n",
        "{ \"n\": \"x\" }\n",
        "###\n",
        "POST /login\n",
        "Content-Type: application/x-www-form-urlencoded\n",
        "\n",
        "user=a%40b&password={{pw}}&\n",
        "remember=1\n",
        "###\n",
        ":method: GET\n",
        ":path = /a\n",
        "PATCH /no/blank/line\n",
        "{\"a\": null}\n",
        "###\n",
        "get https://example.com\n",
        "\n",
        "[content of the page]\n",
    );
    readings("http", Lang::Http, text);
}

/// GraphQL's readings (X-209, a scanner of ada's own): operations with variables, defaults and
/// directives, aliases, arguments' values of every kind, fragments, spreads and inline fragments;
/// a schema's types, their descriptions, fields, arguments and defaults, interfaces, unions,
/// enums, inputs, scalars, directives' definitions with their locations, extensions, the root
/// types; strings' escapes, block strings over lines, comments. The departures from bat's grammar
/// are pinned in ada-parse's `graphql` tests.
#[test]
fn graphql() {
    let text = concat!(
        "# An operation, a fragment\n",
        "query HeroNameAndFriends($episode: Episode = JEDI, $first: Int! = 10) @live {\n",
        "  hero(episode: $episode) {\n",
        "    name\n",
        "    smallPic: profilePic(size: 64, ratio: 1.5e0)\n",
        "    friends(first: $first, filter: {kinds: [HUMAN, DROID], since: null}) {\n",
        "      ...FriendParts @include(if: true)\n",
        "      ... on Droid { primaryFunction }\n",
        "      ... @skip(if: false) { id }\n",
        "    }\n",
        "  }\n",
        "}\n",
        "\n",
        "fragment FriendParts on Character {\n",
        "  __typename, name\n",
        "}\n",
        "\n",
        "mutation { like(id: \"a\\u00e9\\n\\q\") }\n",
        "subscription OnReview { reviewAdded { stars } }\n",
        "{ type: field query on }\n",
        "\n",
        "\"\"\"\n",
        "The schema's root types.\n",
        "  Indented, with a \\\"\"\" in it.\n",
        "\"\"\"\n",
        "schema @link(url: \"https://specs.apollo.dev/federation/v2.3\") {\n",
        "  query: Query\n",
        "  mutation: Mutation\n",
        "}\n",
        "\n",
        "\"A character in the films\"\n",
        "interface Character implements Node {\n",
        "  id: ID!\n",
        "  friends(first: Int = 10, after: String): [Character]!\n",
        "}\n",
        "\n",
        "type Droid implements Character & Node @key(fields: \"id\") {\n",
        "  \"Its id\"\n",
        "  id: ID!\n",
        "  primaryFunction: String @deprecated(reason: \"Use `function`.\")\n",
        "  tags: [[String!]!]\n",
        "}\n",
        "\n",
        "type Legacy implements A, B\n",
        "union SearchResult = | Human | Droid\n",
        "enum Episode { NEWHOPE EMPIRE @deprecated JEDI }\n",
        "input ReviewInput @oneOf { stars: Int! = 5, commentary: String }\n",
        "scalar DateTime @specifiedBy(url: \"https://scalars.graphql.org/andimarek/date-time\")\n",
        "directive @auth(requires: Role = ADMIN) repeatable on OBJECT | FIELD_DEFINITION\n",
        "  | VARIABLE_DEFINITION\n",
        "extend type Query { droids(first: Int = -1): [Droid!]! }\n",
        "extend schema @link(url: \"x\")\n",
    );
    readings("graphql", Lang::GraphQL, text);
}

/// Fish's readings (X-210, a scanner of ada's own): a shebang, functions with options, keywords
/// where a command stands and the same words as arguments, `and`/`or`/`not`/`!`, decorators,
/// tests' brackets, loops, `switch`, options (short, long, a long one's value, `--`), quotes and
/// their escapes, variables and slices, command substitutions (`(…)`, `$(…)`, in a string, a slice
/// of one), brace expansions, globs, `~`, assignments before a command, redirections and pipes,
/// a `{ … }` block, continued lines (a comment among them), strings over lines, regexes in `string
/// match -r` and `string replace -r`. The departures from bat's grammar are pinned in ada-parse's
/// `fish` tests.
#[test]
fn fish() {
    let text = concat!(
        "#!/usr/bin/env fish\n",
        "# A prompt, and its helpers\n",
        "function fish_prompt --description 'Write out the prompt' -a last_status\n",
        "    set -l normal (set_color normal)\n",
        "    if test $last_status -ne 0; and not set -q __fish_quiet\n",
        "        echo -n (set_color red)\"[$last_status]\"$normal' '\n",
        "    else if ! command -q git; or [ -z \"$PWD\" ]\n",
        "        builtin echo -s $USER @ (prompt_hostname) ' ' (prompt_pwd) '> '\n",
        "    end\n",
        "end\n",
        "\n",
        "for f in ~/.config/fish/conf.d/*.fish **/*.fish -x\n",
        "    source $f 2>/dev/null; or echo \"can't read $f[1..-1]\" >&2\n",
        "end\n",
        "\n",
        "switch (uname)\n",
        "    case Linux 'Free*'\n",
        "        set -gx BROWSER firefox\n",
        "    case '*'\n",
        "        return 1\n",
        "end\n",
        "\n",
        "while read -l line\n",
        "    string match -rq '^\\s*(#|$)' -- $line; and continue\n",
        "    set -l kv (string replace -r -- '^(\\w+)=(.*)$' '$1 $2' $line)[1]\n",
        "    echo {a,b}{1,2} \\x41\\n\\$HOME $$kv \"$(date +%s) s\" | tee -a out.log &| less\n",
        "end <input.txt >>output.txt 2>&1\n",
        "\n",
        "LANG=C FOO=(pwd) command ls --color=auto -- -not-an-option\n",
        "{ echo one; echo two } > both.txt &\n",
        "make \\\n",
        "    # a comment in the middle\n",
        "    install\n",
        "set -l long 'a string\n",
        "over two lines' \"and \\\"another\\\n",
        "one\"\n",
        "echo if end function -h # keywords as words\n",
        "begin --help; and true\n",
    );
    readings("fish", Lang::Fish, text);
}

/// AWK's readings (X-243, a scanner of ada's own, read as gawk's tokenizer does): a `#!` line,
/// `BEGIN` and `END`, patterns, regexes (bracket expressions with a `/` and an escape, `\y`,
/// intervals) and divisions told apart by what stands before them, strings that are regexes
/// (after `~`, first in `gsub`), `printf`'s and `sprintf`'s conversions, escapes, fields (`$1`,
/// `$NF`, `$(…)`), awk's variables, functions and their parameters over lines, calls, builtins,
/// control words, `switch`, `getline` and redirections, comments right after a token, strings,
/// regexes and statements that a `\` takes over a line's end, numbers, gawk's `@include`,
/// `@namespace`, `space::name`, `@f()` and `_"…"`; then a program in the shell's quotes, over
/// lines, with the shell's words spliced in. The departures from bat's grammar are pinned in
/// ada-parse's `awk` tests.
#[test]
fn awk() {
    let text = concat!(
        "#!/usr/bin/gawk -f\n",
        "@include \"lib.awk\"\n",
        "@namespace \"report\"\n",
        "# totals by user\n",
        "BEGIN { FS = \"[ \\t]+\"; OFS = \"\\t\"; n = 0x1F + 1.5e3 / .5 }\n",
        "/^#/ || !NF { next }# a comment\n",
        "$1 ~ /^[^\\]\\/[:space:]/]{2,}\\y/ && $2 !~ \"\\\\.log$\" {\n",
        "    sum[$1, $NF] += $(NF - 1) / 1024 / n++\n",
        "    if (!($1 in seen)) seen[$1] = 1; else delete seen[$1]\n",
        "}\n",
        "NR == 1, /end/ { print > \"out.txt\"; print $0 >> file; print | \"sort -n\" }\n",
        "function max(a, b, # the larger\n",
        "             i, tmp)\n",
        "{\n",
        "    return a > b ? a : b\n",
        "}\n",
        "func util::trim(s) { gsub(\"^ +| +$\", \"\", s); return s }\n",
        "{\n",
        "    while ((getline line < FILENAME) > 0) x = x \"it's \\\"\" line \"\\\"\"\n",
        "    do { y ^= 2; z **= 3 } while (y <= 10 && z != 4)\n",
        "    for (i = 1; i <= NF; i++) printf \"%-10s|%5.2f%%\\n\", $i, i / NF\n",
        "    switch (toupper(substr($0, 1, 1))) {\n",
        "    case \"A\": break\n",
        "    case /^[0-9]/: s = sprintf(\"%s %d\", max(1, 2), util::trim(t)); break\n",
        "    default: exit 1\n",
        "    }\n",
        "    total = one + \\\n",
        "        two / 2 / 3\n",
        "    msg = \"over \\\n",
        "two lines\" _\"translated\" @fn(1)\n",
        "    if (/a[b\\\n",
        "c]d/) length / 2\n",
        "}\n",
        "END { close(\"sort -n\"); cmd |& getline r; print length, ENVIRON[\"HOME\"] }\n",
    );
    readings("awk", Lang::Awk, text);
    let text = concat!(
        "awk '{ print $1 / 2 }' \"$f\" | sort\n",
        "total=$(awk -F: -v max=\"$max\" '\n",
        "  # its own comment, less the apostrophe\n",
        "  $3 > max && /^[a-z]/ { sum += $3 }\n",
        "  END { print sum '\"$extra\"' / 2, \"it'\\''s\" }\n",
        "' /etc/passwd)\n",
        "gawk -f prog.awk '$x' && $AWK {'print $NF'} \"$1\"\n",
        "awk \"{ print \\$1 }\"\n",
    );
    readings("bash_awk", Lang::Bash, text);
}

/// jq's readings (X-244, a scanner of ada's own, read as jq's lexer and parser do): a `#!` line, a
/// comment that a `\` takes over a line's end, modules, definitions and their parameters over
/// lines, keywords, builtins and calls, fields named as keywords, `."a"`, slices, objects' keys
/// (words, strings, variables, formats, expressions) and patterns, strings' `\(…)` nested and
/// over lines, strings over lines, escapes, `@format` strings, regexes (through the string's
/// escapes, joined, over a `\(…)`, `split`'s with its flags), numbers, every operator; then
/// filters in the shell's quotes, over lines, with the shell's words spliced in. The departures
/// from bat's grammar are pinned in ada-parse's `jq` tests.
#[test]
fn jq() {
    let text = concat!(
        "#!/usr/bin/env -S jq -f\n",
        "# a comment, it's \\\n",
        "  gone on here\n",
        "module {name: \"m\", \"version\": 1.5e-3};\n",
        "import \"a/b\" as lib; import \"data\" as $data;\n",
        "include \"c\" {search: \"./\"};\n",
        "def addvalue(f): f as $x | map(. + $x);\n",
        "def lib::pick($a;\n",
        "              b): # its parameters\n",
        "  def inner: $a % 2 - 1; inner, b;\n",
        "if .a == null then .if.end elif (.b | not) and true then ..|numbers else empty end\n",
        "| .users[] | .\"first name\"?[2:-1] // .[\"a\"] , .5 * 1.\n",
        "| {if: 1, name, $x, $__loc__, \"k \\(.a)\": [f, g], @base64 \"z\": 2, (.k | tostring): {a: -1}}\n",
        "| . as {name: $n, $id, tags: [$t]} ?// [$n] | $ENV.HOME, $data::data\n",
        "| \"a \\(.b | map(\"<\\(. + 1)>\") | join(\", \")) c\\n\\u00e9\\\"\"\n",
        "| \"over \\(\n",
        "    if $n then \")\" else {} end\n",
        "  ) and # no comment\n",
        "  its end\" | @sh \"rm \\(.)\"\n",
        "| test(\"^\\\\s*(?<year>[0-9]{4})-\\\\d+$\"; \"x\") or (gsub(\"[^a-z]+\"; \"-\") | contains(\"a+\"))\n",
        "| capture(\"(\" + $n + \"|b\\(.c)+)$\"), split(\"a+\"), split(\", *\"; null)\n",
        "| reduce .[] as $i (0; . + $i) | foreach .[] as [$i, $j] (0; . + $i; [$j, .])\n",
        "| label $out | try (1, break $out) catch error(\"x: \\(.)\")\n",
        "| .a = 1 | .a |= 2 | .a += 3 | .a -= 4 | .a *= 5 | .a /= 6 | .a %= 7 | .a //= 8\n",
        "| select(.a != 1 and .b <= 2 or .c >= 3 and .d < 4 and .e > 5)\n",
    );
    readings("jq", Lang::Jq, text);
    let text = concat!(
        "jq -r '.a[] | select(.b == \"c\") | .d' \"$f\" | sort\n",
        "body=$(jq -nc --arg name \"$name\" --argjson n 1 '\n",
        "  # its own comment\n",
        "  {name: $name, n: $n,\n",
        "   text: \"\\($name) is\n",
        "   \\($n | tostring)\"}\n",
        "  | .['\"$i\"'] | \"it'\\''s \\(.a)\"\n",
        "' <<< \"{}\")\n",
        "jq -rf prog.jq '$x' && $JQ '.[]' \"$1\"\n",
        "jq \".a == \\\"$b\\\"\" f\n",
    );
    readings("bash_jq", Lang::Bash, text);
}

/// Batch File's readings (X-211, a scanner of ada's own, read as `cmd.exe` parses a line): `@`,
/// `rem` and `::` comments, labels (what follows one's name), commands where a command stands and
/// the same words as arguments, `&`, `&&`, `||`, `|`, redirections and their handles, `nul`,
/// `if` (`/i`, `not`, the tests, `==` glued and spaced, `EQU`), blocks over lines and `else`, a
/// `)` closing a block wherever it stands, `for` (its options, its variable, `in`, a set over
/// lines, `do`, a body block, `for /f`'s command line and its escaped operators), `goto` and
/// `call` (`:eof`, a label, a script, a command), `set` (a value, a quoted one, `/p`, `/a`),
/// variables by cmd's phases (`%name%`, a substring, a substitution, parameters, `%~dp0`, `%%`, a
/// loop's `%%~nxf`, dynamic variables, `!delayed!`), strings (a `^` plain in them), escapes, `^`
/// joining lines, numbers. The departures from bat's grammar are pinned in ada-parse's `batch`
/// tests.
#[test]
fn batch() {
    let text = concat!(
        "@echo off\n",
        "rem Builds the project (a comment) & more of it\n",
        ":: another comment\n",
        "setlocal EnableDelayedExpansion\n",
        "cd /d \"%~dp0\" || exit /b 1\n",
        "if /i not \"%1\"==\"\" (\n",
        "    set \"TARGET=%~1\"\n",
        ") else if %ERRORLEVEL% EQU 0 (set TARGET=all) else echo copy is an argument here\n",
        "if exist build\\out.txt del /q build\\out.txt >nul 2>&1\n",
        "if defined CI if errorlevel 1 goto :fail\n",
        "for /f \"tokens=1,2 delims==\" %%a in ('set ^| findstr /b \"PATH\" 2^>nul') do (\n",
        "    echo %%a is %%~nxb\n",
        ")\n",
        "for %%f in (\n",
        "    one.txt, two.txt\n",
        ") do call :process \"%%f\" & echo !count!\n",
        "set /a count=(count+1)*0x10, rest%%=3\n",
        "set /p answer=Continue (y/n)? \n",
        "set name=%USERNAME:~0,3%-%DATE:/=-% ^& more\n",
        "echo %CD% %random% \"a ^ b\" Done^^! 100%% ^\n",
        "  and the next line\n",
        "(echo inside) & type nul > empty.txt\n",
        "goto :eof\n",
        "\n",
        ":process  the file to process\n",
        "call build.bat %* | more\n",
        "call set X=%%Y%%\n",
        "goto eof\n",
        ":fail\n",
        "exit /b 2\n",
    );
    readings("batch", Lang::Batch, text);
}

/// Elixir's readings (X-138, a scanner of ada's own): a hashbang, a module's head, `@moduledoc`
/// and `@doc` (a heredoc, a `~S` one, a string, `false`), attributes, `use`/`import`/`alias`,
/// function heads with guards, defaults and `do:`, a head across lines, a protocol's head without
/// a body, `defimpl`, keys (quoted too), atoms (quoted and operators'), captures, pins,
/// characters, numbers, strings with escapes and `#{…}`, charlists, heredocs (one holding its
/// delimiter past a line's start), sigils (lowercase, uppercase with an escaped delimiter,
/// multi-letter, word lists with modifiers), `fn` with `when`, binaries with types, comments and
/// sections, regexes in sigils and `Regex.compile`, SQL in Ecto's `fragment(`, a repository's
/// `query!(` and a migration's `execute`, a HEEx template with islands. The departures from
/// bat's grammar are pinned in ada-parse's `elixir` tests.
#[test]
fn elixir() {
    let text = concat!(
        "#!/usr/bin/env elixir\n",
        "defmodule MyApp.Accounts do\n",
        "  @moduledoc \"\"\"\n",
        "  Accounts, `#{__MODULE__}`.\n",
        "      iex> ~s\"\"\"\n",
        "      ...> \"\"\"\n",
        "  \"\"\"\n",
        "  use Ecto.Schema\n",
        "  import Ecto.Query, only: [from: 2]\n",
        "  alias MyApp.{Repo, User}\n",
        "  @max 1_000\n",
        "  @doc ~S\"raw\"\n",
        "  @doc false\n",
        "  def get(id, opts \\\\ []) when is_integer(id) and id > 0, do: Repo.get(User, id)\n",
        "  defp head(a,\n",
        "            b)\n",
        "       when is_binary(a) do\n",
        "    %{\"key\": 1, name: a, ok: :ok, op: :<>, q: :\"x #{b}\"}\n",
        "    |> Enum.map(&String.upcase/1)\n",
        "    |> Enum.filter(&valid?/1)\n",
        "    x = [?a, ?\\n, 0x1F, 1.5e-3, ^pin, 'chars', \"s \\t #{a <> b}\"]\n",
        "    f = fn y when y > 0 -> y; _ -> nil end\n",
        "    <<len::size(8), rest::binary-size(len), \"ab\", 1::utf8>> = x\n",
        // X-231: a character, a sigil and comments in a binary
        "    <<?\", b::8, # it's\n",
        "      ~s|\"|, c::binary # don't\n",
        "    >> = x\n",
        "    ~w(a b c)a ++ ~S(p \\) q) ++ ~HTML\"<p>\"\n",
        "    r = ~r/^(?<y>\\d{4})-[a-z\\/]+$/iu\n",
        "    Regex.compile!(\"^\\\\d+$\")\n",
        "    from(u in User, where: fragment(\"lower(?) = ?\", u.email, ^a))\n",
        "    Repo.query!(\"SELECT * FROM users WHERE id = $1\", [b]) # done\n",
        "  end\n",
        "  ## Section\n",
        "  def render(assigns) do\n",
        "    ~H\"\"\"\n",
        "    <div class={@class} phx-click=\"go\">\n",
        "      <.link navigate={~p\"/a\"}>{@name}</.link>\n",
        "      <%= if @x do %><b>&amp;</b><% end %>\n",
        // X-231: a comment ends with its island
        "      {# it's here}<% # don't %><i>x</i>\n",
        "    </div>\n",
        "    \"\"\"\n",
        "  end\n",
        "end\n",
        "defprotocol Size do\n",
        "  def size(data)\n",
        "end\n",
        "defimpl Size, for: BitString do\n",
        "  def size(s), do: byte_size(s)\n",
        "end\n",
        "defmodule MyApp.Repo.Migrations.Index do\n",
        "  def up, do: execute \"CREATE INDEX i ON users (lower(email))\"\n",
        "end\n",
    );
    readings("elixir", Lang::Elixir, text);
}

/// Haskell's readings (X-136, a scanner of ada's own): pragmas, a module's head with its export
/// list, imports, CPP's lines, data declarations with records and deriving clauses, classes and
/// instances, type signatures across lines, operators read whole and in parentheses, backticks,
/// comments (`-->` an operator), numbers, characters, strings with escapes and a gap,
/// quasi-quotes (text, SQL, a regex), Template Haskell's quotes as code, SQL in a call's string,
/// regexes after `=~` and `mkRegex`; types wherever Haskell has one (X-143): a record's fields
/// across lines, a GADT's constructors, `a, b ::`, `::` starting a line, `let f ::`, a pattern
/// synonym's signature, deriving clauses with strategies and `via`, an instance's head across
/// lines, annotations. The departures from bat's grammar are pinned in ada-parse's `haskell`
/// tests.
#[test]
fn haskell() {
    let text = concat!(
        "{-# LANGUAGE OverloadedStrings,\n",
        "             QuasiQuotes #-}\n",
        "-- | The module.\n",
        "module Data.Foo\n",
        "  ( Foo (..), bar, (<+>)\n",
        "  , module X\n",
        "  ) where\n",
        "import qualified Data.Map.Strict as M\n",
        "import Data.List (sortBy, foldl')\n",
        "#if MIN_VERSION_base(4,8,0)\n",
        "import Data.Functor ((<&>))\n",
        "#endif\n",
        "data Foo a = Foo { fooX :: !Int, fooY :: a }\n",
        "  | Bar deriving (Show, Eq)\n",
        "newtype Wrap = Wrap Int deriving newtype Num\n",
        "class (Eq a) => Container f a where\n",
        "  empty :: f a\n",
        "instance Show Wrap where\n",
        "  show (Wrap x) = \"Wrap \" ++ show x\n",
        "infixl 6 <+>\n",
        "(<+>) :: Foo a -> Foo a -> Foo a\n",
        "a <+> _ = a\n",
        "bar :: forall a. (Ord a, Show a)\n",
        "    => [a] -> M.Map a Int -> IO ()\n",
        "bar xs m = do\n",
        "  let n = 0x1F + 0o17 + 0b101 + 1_000 + 1.5e-3 + 0x1.8p3\n",
        "      c = 'x' : '\\n' : '\\^C' : 'λ' : []\n",
        "  x <- pure $ M.lookup n m <*> y `div` 2 >>= f &&& g\n",
        "  case x of\n",
        "    Just v | v > 0 -> print v --> w\n",
        "    _ -> pure () -- done\n",
        "  where\n",
        "    s = \"a \\\"b\\\" \\1234 \\SOH gap \\\n",
        "        \\on\" ++ [r|raw|] {- a {- nested -} comment -}\n",
        "    q = [sql| SELECT a FROM t WHERE b = ? |]\n",
        "    r = [re|^(\\d+)-(\\w+)$|]\n",
        "    t = [d| f = $(g 'h ''T) |]\n",
        "    u = query conn \"SELECT id FROM users WHERE age > ?\" (Only n)\n",
        "    v = s =~ \"^[a-z]+(x|y)$\" || isJust (mkRegex \"a.b\")\n",
        "data R = R\n",
        "  { rA, rB :: {-# UNPACK #-} !Int -- ^ doc\n",
        "  , rC ::\n",
        "      Map Int String\n",
        "  }\n",
        "  deriving stock (Eq, Generic)\n",
        "  deriving anyclass ToJSON\n",
        "  deriving (Semigroup) via (Sum Int)\n",
        "data T a where\n",
        "  TInt, TOne :: Int -> T Int\n",
        "  TRec :: { tf :: Int } -> T Int\n",
        "pattern Pair :: a -> b -> (a, b)\n",
        "f, g\n",
        "  :: (Monad m)\n",
        "  => m ()\n",
        "f = let k :: Int\n",
        "        k = read \"1\" :: Int in pure (k :: Int, ())\n",
        "instance\n",
        "  (Show a) =>\n",
        "  Show (W a) where\n",
        // a string over lines (X-234)
        "m = \"\"\"\n",
        "  a \"b\" {- \\n \\\"\"\" \\\n",
        "  \\ c\n",
        "  \"\"\" <> query c \"\"\"\n",
        "  SELECT \"d\" FROM t\"\"\" e\n",
    );
    readings("haskell", Lang::Haskell, text);
}

/// Literate Haskell's readings (X-136): prose plain, Bird tracks, `\begin{code}` blocks and
/// markdown-unlit's fences around Haskell's code.
#[test]
fn literate_haskell() {
    let text = concat!(
        "\\section{Prose}\n",
        "Some prose with \"quotes\" -- and dashes.\n",
        "\n",
        "> main :: IO ()\n",
        "> main = putStrLn \"hi\" -- c\n",
        "\n",
        "\\begin{code}\n",
        "f :: Int -> Int\n",
        "f = (+ 1)\n",
        "\\end{code}\n",
        "``` haskell\n",
        "g = 'x'\n",
        "```\n",
        "h = \"prose\"\n",
    );
    readings("literate_haskell", Lang::LiterateHaskell, text);
}

/// Java's readings (ADR-40): an annotation's line end and the next line's indent, `default ->` a
/// lambda's parameter, Javadoc's HTML and block tags, generics, lambdas, text blocks, the SQL
/// marker before a string (phase 4).
#[test]
fn java() {
    let text = concat!(
        "package org.example.app; // the app\n",
        "import java.util.*;\n",
        "import static org.junit.Assert.assertEquals;\n",
        "/** Doc with <a href=\"x\" id=y class='z'>link</a>, <my-tag Bad>x</my-tag>, <!-- c -->\n",
        " * &amp; &#169; &bad <> a<b List<String> {@code a {b} c} {@inheritDoc} {@value Foo#BAR}\n",
        " * {@linkplain java.util.List#add(Object, int) the add}\n",
        " * @see Foo#bar(int, String)\n",
        " * @hidden unknown\n",
        " *   so this stays <b>plain</b>\n",
        " * @param <T> the type\n",
        "@param at the line's start\n",
        " * @return the {@code value\n",
        " *   across} lines */\n",
        "@SuppressWarnings({\"unchecked\", \"rawtypes\"})\n",
        "@org.example.Ann(value = 1, other = @Inner(x = \"y\"), arr = {1, 2})\n",
        "public abstract class Foo<T extends Comparable<? super T> & Serializable> extends com.x.Bar<T> implements Baz {\n",
        "    private static final long A = 0x1FL, B = 0b1010_1010L, C = 0_17, D = 09, E = 1.5e-3f, F = .5d, G = 0x1.8p3;\n",
        "    protected int[] arr = new int[] {1, 2}, more[] = {};\n",
        "    char c = '\\'', d = '\\u00e9'; String s = \"unterminated\n",
        "    static { init(); }\n",
        "    @Override\n",
        "    public <R> List<R> map(final java.util.function.Function<? super T, ? extends R> f, int... xs) throws IOException {\n",
        "        var list = new ArrayList<String>(10); Runnable r = () -> { System.out.println(\"x\"); };\n",
        "        list.forEach(e -> f(e)); list.stream().map(String::valueOf); Foo.<String>bar(); Foo.class; T.x;\n",
        "        int x = a < b ? -1 : 1, y = x >>> 2; x >>= 1; x %= 2; boolean q = !(x != y) && x == y || ~x > 0;\n",
        "        if (o instanceof String s) { return null; } else { }\n",
        "        switch (x) { case 1: break; case FOO -> g(); default -> {} default: continue; }\n",
        "        for (int i = 0; i < 10; i++) { } try (var in = open(f)) { } catch (IOException | RuntimeException e) { } finally { }\n",
        "        assert x > 0 : \"msg\"; synchronized (this) { this.x = super.y; }\n",
        "        Object o = new Object() { @Override public String toString() { return \"\"; } };\n",
        "        goto label; const int K = 1; 1abc(); $x = 1; foo$bar(); x = 1.foo;\n",
        "    }\n",
        "    public @interface Ann { String value() default \"x\"; Class<?> c() default Object.class; }\n",
        "    enum Color { RED, GREEN(\"g\") { void x() {} }, BLUE;\n",
        "        private final int v;\n",
        "    }\n",
        "    record P(int x, int y) implements I { }\n",
        "    x = y %> z;\n",
        "}\n",
        "public sealed interface Shape<T> permits Circle, a.b.Square { record Circle(@N double r) implements Shape { Circle { } } }\n",
        "non-sealed abstract class Square extends Outer<A, B>.Inner { byte @N [] raw; void f(Outer<A>.Inner in, Object @N ... os) { } }\n",
        "class Modern { int f() { record Local(int a) { } enum E { ONE } var record = when(yield);\n",
        "        return switch (o) { case 1, 2 -> { yield 3; } case RED, Blue -> 4; case Circle c when c.r() > 1 -> 5; case null, default -> 6;\n",
        "            case Pair(var a, Pair(int b, _)) when (a > b) -> a; }; }\n",
        "    void g() { if (o instanceof Pair(var a, _) && A < b) foo(switch (x) { default -> 1; }, c ? (y) -> y : z); t._1(); } }\n",
        "import module java.base;\n",
        "/// Markdown `List<String>`, {@code x} and [text][Foo#bar(int)]\n",
        "/// @param args the arguments */ and on\n",
        "void main(String[] args) { println(\"\\u0041\\101\"); }\n",
        "/* block /* not nested */ /** doc */ /***/ /**/ // line /* with a block\n",
        "module com.example.mod { requires transitive java.base; exports com.example.api to other.mod; provides a.Spi with a.Impl; }\n",
        // X-251's: a header's bound with a `.`, a declaration's `(` on the next line, a type in capitals, a comparison
        // after a capital, values in braces, Javadoc's text that is no HTML
        "class Own<T extends Outer.In<T>> { static byte[] RC4(int N) { return HttpRequest.GET(N, Direction.N); }\n",
        "    Own\n",
        "        (DTO dto, java.util.UUID id) { boolean b = Position.y - Radius < Boundary.y; }\n",
        "    int[][] m = { { 1 }, new int[a[0]] }, last = switch (x) { default -> 1; }, more;\n",
        "    /** By <me@example.com>, a Class<T> <pre>{@code\n",
        "     *  @Override List<A> a; }</pre> {@return the {@code x}} {@snippet : y } */\n",
        "    @Select({\"SELECT a\", \"FROM t\"}) @Pattern(regexp = \"a+\") String s = db.prepareStatement(X + \"LIMIT 1\");\n",
        "}\n",
    );
    readings("java", Lang::Java, text);
}

/// C++'s readings (X-057's scanner, of ada's own): the preprocessor (a disabled branch a comment,
/// `#if 1`'s else branch, `#pragma mark`), an upper-case macro call on its own line, raw strings
/// across lines, class, method and function definitions (a friend class, a trailing return type,
/// `delete[]`); an enum's underlying type and a base list's type words types, a lambda's `-> int` a
/// type (ada-parse's `cc` tests).
#[test]
fn cpp() {
    let text = concat!(
        "#include <vector>\n",
        "#include \"local.h\" // why\n",
        "#define MAX(a, b) ((a) > (b) ? (a) : (b))\n",
        "#define NAME \"x\" \\\n",
        "  \"continued\"\n",
        "#if 0\n",
        "int disabled(); #if nested\n",
        "#endif\n",
        "#else\n",
        "int enabled;\n",
        "#endif\n",
        "#if 1\n",
        "int on;\n",
        "#else\n",
        "int off;\n",
        "#endif\n",
        "#ifdef __cplusplus\n",
        "extern \"C\" {\n",
        "#endif\n",
        "/* = banner = */\n",
        "namespace foo::bar {\n",
        "using namespace std;\n",
        "using Alias = std::map<int, std::string>;\n",
        "template <typename T, class... Rest> class Widget final : public Base<T>, private virtual Other {\n",
        " public:\n",
        "  Widget(int x) : x_(x), y_{2} {}\n",
        "  ~Widget() override;\n",
        "  explicit operator bool() const noexcept { return mFlag && m_ready; }\n",
        "  Widget& operator=(const Widget&) = delete;\n",
        "  static_assert(sizeof(T) > 0, \"size\");\n",
        "  friend class Other;\n",
        "  virtual void run() = 0;\n",
        "  auto get() const -> decltype(x_) { return this->x_; }\n",
        " private:\n",
        "  int x_ = 0b1010'1010, y_ = 0x1.8p3, z_ = 017, w_ = 1'000'000ull;\n",
        "  double d_ = 1.5e-3f, e_ = .5L;\n",
        "};\n",
        "struct Point { int x, y; };\n",
        "enum class Color { Red, Green = 2 };\n",
        "union U { int i; float f; };\n",
        "typedef struct node node_t;\n",
        "int Widget::count = 0;\n",
        "std::vector<int> make(size_t n, const char* s = nullptr) {\n",
        "  auto raw = R\"delim(one\n",
        ")\" still )delim\";\n",
        "  auto lam = [&](int a) mutable { return a * 2; };\n",
        "  if (n <= 0 || !s) { throw std::runtime_error(\"bad %d\\n\"); }\n",
        "  for (auto& v : list) v.push_back(static_cast<int>(n));\n",
        "  switch (n) { case 1: break; default: goto done; }\n",
        "done:\n",
        "  printf(\"%5.2f %s %%\", 1.0, u8\"x\");\n",
        "  ptr->member.call<int>(1)->field;\n",
        "  delete[] arr; new int[3];\n",
        "  TEST_MACRO(a, sizeof(b), \"c\")\n",
        "  return std::move(n);\n",
        "}\n",
        "}  // namespace foo::bar\n",
        "#ifdef __cplusplus\n",
        "}\n",
        "#endif\n",
        "#pragma mark Section\n",
        "#error \"stop\" here\n",
        "export module foo.bar:part;\n",
        "import <vector>;\n",
        "export import std;\n",
        "template <class T> concept Num = std::is_arithmetic_v<T>;\n",
        "struct alignas(16) [[nodiscard]] Vec { int x; void go(int, size_t n); };\n",
        "class EXPORT Foo::Impl final : public Base {\n",
        "public slots:\n",
        "  void clicked();\n",
        "signals:\n",
        "  void changed(int v);\n",
        "};\n",
        "template <> struct std::hash<Foo *> {\n",
        "  size_t seed = 0;\n",
        "};\n",
        "enum struct K { A = 1 };\n",
        "bool in = x < 0 || x > 9; auto t = 100ms + 10_km + 12qq;\n",
        "#pragma message(\"https://example.org\") // note\n",
        "#if 0 || X\n",
        "int on;\n",
        "#endif\n",
    );
    readings("cpp", Lang::Cpp, text);
}

/// C's readings (C++'s scanner, X-057's): C's top level (a type, a function's name before its
/// parameters, a call's group, a struct and an enum), the global `#if` rules and branches, a float
/// ending on its `.`, a hex number before a name, C's strings, escapes and placeholders, and a
/// continued `#define` whose body ends with its last line.
#[test]
fn c() {
    let text = concat!(
        "#include <stdio.h>\n",
        "#include \"local.h\" /* why */\n",
        "#define MAX(a, b) ((a) > (b) ? (a) : (b))\n",
        "#define HALF 1.\n",
        "#if 0\n",
        "int disabled(void); #if nested\n",
        "#endif\n",
        "#else\n",
        "int enabled;\n",
        "#endif\n",
        "#if 1\n",
        "static int on;\n",
        "#else\n",
        "int off;\n",
        "#endif\n",
        "#ifdef HAVE_X\n",
        "{ int braced; }\n",
        "#elif defined(Y)\n",
        "extern long y;\n",
        "#endif\n",
        "typedef struct node { struct node *next; int value; } node_t;\n",
        "enum color { RED, GREEN = 2 };\n",
        "union u { int i; float f; };\n",
        "static const char *names[] = { \"a\", \"b\\n\", L\"wide\" };\n",
        "GType qmi_get_type (void) G_GNUC_CONST;\n",
        "API_EXPORT int\n",
        "count_items(const struct list *l, size_t n)\n",
        "{\n",
        "  int total = 0x1fUL + 017 + 1e3 + .5f + 0x__bad;\n",
        "  for (size_t i = 0; i < n; i++) {\n",
        "    if (l->items[i].ok && !l->skip) total += sizeof(l->items[i]);\n",
        "    else continue;\n",
        "  }\n",
        "  switch (total) { case 1: break; default: goto done; }\n",
        "done:\n",
        "  printf(\"%5.2f %s %%\\n\", 1.0, u8\"x\");\n",
        "  memcpy(dst, src, n); FOO_BAR(x)\n",
        "  return total > 0 ? total : -1;\n",
        "}\n",
        "#pragma mark Section\n",
        "#error \"stop\" here\n",
        "#define NAME \\\n",
        "          OTHER_NAME\n",
        "\n",
        "extern \"C\" {\n",
        "int proto(int, const char *restrict s, size_t);\n",
        "}\n",
        "typedef struct __attribute__((packed)) { int a; } pk_t;\n",
        "typedef void (*cb_t)(int *a);\n",
        "typedef struct x X, *PX;\n",
        "_Static_assert(sizeof(int) == 4, \"x\"); static _Noreturn void die(void);\n",
        "constexpr _BitInt(3) k = 3wb; typeof(k) *p = nullptr;\n",
        "struct S { enum kind k : 2; struct RECT r; };\n",
    );
    readings("c", Lang::C, text);
}

/// Objective-C's readings (X-134, C's scanner with Objective-C's words and tokens): `@interface`'s
/// name, super class, category and protocols; `@property`'s attributes; method heads over lines and
/// a macro after one (bat leaves the `@interface` there); sends whose receiver is a send, a member
/// or a cast (bat reads them as brackets); blocks in a send's arguments; the `@` keywords and
/// literals, `%@`, a dictionary's `:`; lightweight generics and `id<…>`; Cocoa's types, functions
/// and classes; SQL in FMDB's and SQLite's strings, a pattern in `NSRegularExpression`'s.
#[test]
fn objc() {
    let text = concat!(
        "#import <Foundation/Foundation.h>\n",
        "@class Bar, Baz;\n",
        "NS_ASSUME_NONNULL_BEGIN\n",
        "@protocol Runner <NSObject>\n",
        "@required\n",
        "- (void)run;\n",
        "@optional\n",
        "+ (nullable instancetype)make:(in NSString *)s, ...;\n",
        "@end\n",
        "@interface Foo<T> : NSObject <Runner, NSCopying> {\n",
        "  @private\n",
        "  __weak id<Runner> _runner;\n",
        "}\n",
        "@property (nonatomic, copy, getter=isOn) NSArray<NSString *> *names;\n",
        "@property (class, readonly) void (^handler)(NSError * _Nullable error);\n",
        "- (void)runWithBlock:(void (^)(BOOL finished))completion NS_SWIFT_NAME(run(block:));\n",
        "- (instancetype)initWithName:(NSString *)name\n",
        "                       count:(NSInteger)count NS_DESIGNATED_INITIALIZER;\n",
        "@end\n",
        "@interface Foo (Private)\n",
        "@end\n",
        "static NSString * const kKey = @\"key\";\n",
        "@implementation Foo\n",
        "@synthesize names = _names;\n",
        "- (instancetype)initWithName:(NSString *)name count:(NSInteger)count\n",
        "{\n",
        "  self = [super init];\n",
        "  if (self) { _names = [name copy]; self.count = count; }\n",
        "  return self;\n",
        "}\n",
        "- (void)go {\n",
        "  id x = [[[Foo alloc] initWithName:@\"%@ %d\\n\" count:2] autorelease];\n",
        "  [[NSNotificationCenter defaultCenter] addObserver:self selector:@selector(go:with:) name:nil object:nil];\n",
        "  [self.view addConstraint:[NSLayoutConstraint constraintWithItem:x\n",
        "                                                        attribute:NSLayoutAttributeTop\n",
        "                                                        relatedBy:0]];\n",
        "  [UIView animateWithDuration:0.3 animations:^{\n",
        "    switch (x.tag) { case 1: break; default: break; }\n",
        "  } completion:^(BOOL finished) {\n",
        "    [self done];\n",
        "  }];\n",
        "  NSArray *a = @[@1, @\"two\", @(x.count), @YES];\n",
        "  NSDictionary *d = @{ @\"k\": @1, kKey: a[0] };\n",
        "  for (id obj in a) { [obj run]; }\n",
        "  @try { [self run]; } @catch (NSException *e) { @throw; } @finally { }\n",
        "  @synchronized (self) { @autoreleasepool { NSLog(@\"%@\", NSStringFromClass([self class])); } }\n",
        "  CGRect r = CGRectZero; SEL s = @selector(go); BOOL ok = YES; Class c = Nil;\n",
        "  FMResultSet *rs = [db executeQuery:@\"SELECT * FROM t WHERE a = ?\", @1];\n",
        "  sqlite3_prepare_v2(h, \"SELECT a \"\n",
        "                        \"FROM t\", -1, &stmt, NULL);\n",
        "  NSRegularExpression *re = [NSRegularExpression regularExpressionWithPattern:@\"^[a-z]+\\\\d$\" options:0 error:nil];\n",
        "}\n",
        "@end\n",
        "NS_ASSUME_NONNULL_END\n",
        "typedef NS_ENUM(NSInteger, Mode) { ModeA, ModeB };\n",
        "@property (atomic) enum Mode mode; @property id<Runner> runner NS_AVAILABLE_IOS(7_0);\n",
        "__weak __typeof(self) weakSelf = self;\n",
    );
    readings("objc", Lang::ObjC, text);
}

/// Objective-C++'s readings (X-134, C++'s scanner with Objective-C's words and tokens): C++'s
/// namespaces, classes, templates and lambdas beside an `@implementation`'s ivars, sends with C++
/// in their arguments, a raw SQL string over lines in a Qt call.
#[test]
fn objcpp() {
    let text = concat!(
        "#import \"Bridge.h\"\n",
        "#include <memory>\n",
        "namespace app {\n",
        "class Engine {\n",
        " public:\n",
        "  void run(std::vector<int> &v) { for (auto &x : v) { x++; } }\n",
        "};\n",
        "}  // namespace app\n",
        "@implementation Bridge {\n",
        "  std::unique_ptr<app::Engine> _engine;\n",
        "}\n",
        "- (void)start:(NSArray<NSString *> *)names {\n",
        "  auto f = [&](int x) { return x + 1; };\n",
        "  _engine->run(v);\n",
        "  [self.delegate bridge:self didStart:static_cast<int>(names.count)];\n",
        "  std::string s = [name UTF8String];\n",
        "  query.exec(R\"sql(\n",
        "    SELECT a -- the key\n",
        "    FROM t)sql\");\n",
        "  dispatch_async(dispatch_get_main_queue(), ^{\n",
        "    [self finish];\n",
        "  });\n",
        "}\n",
        "@end\n",
    );
    readings("objcpp", Lang::ObjCpp, text);
}

/// C#'s readings (X-122, a scanner of ada's own, C# 9–12): declarations, members, statements,
/// expressions, generics, casts, lambdas, strings with placeholders and interpolations, doc
/// comments, preprocessor lines, attributes. Departures from bat's grammar (records, `init`, raw
/// strings, patterns, a line comment ending with its line) are pinned in ada-parse's `cs` tests.
#[test]
fn csharp() {
    let text = concat!(
        "// a note // nested\n",
        "/* a block\n",
        "still the block */\n",
        "using System; using static System.Math; using Alias = Some.Name<int>;\n",
        "#region Things\n",
        "#if DEBUG && !RELEASE // why\n",
        "#pragma warning restore\n",
        "#endif\n",
        "namespace A.B.C\n",
        "{\n",
        "    /// <summary>A <see cref=\"Foo\"/> thing, TODO: https://x.y/z</summary>\n",
        "    /// <param name=\"x\">the x</param>\n",
        "    [Serializable, Obsolete(\"old\", error: true)]\n",
        "    [assembly: global::Xunit.Auto._47DEQ.Attr]\n",
        "    public sealed partial class Foo<T, in U> : Bar<T>, IBaz where T : class, new()\n",
        "    {\n",
        "        private readonly int _x = 0x1F_FF, _y = 0b1010;\n",
        "        public event EventHandler<int> Changed;\n",
        "        public string Name { get; private set; } = \"n\";\n",
        "        public int this[int i] => i * 2;\n",
        "        static Foo() : base() { }\n",
        "        ~Foo() { }\n",
        "        public static Foo operator +(Foo a, Foo b) => a;\n",
        "        internal async Task<List<int>> GetAsync(ref int a, out int b, params object[] c)\n",
        "        {\n",
        "            var s = $\"a {x,-10:N2} {{b}} {(y ? 1 : 2)}\" + @\"c:\\dir\"\" {0}\" + $@\"{z}\";\n",
        "            var f = string.Format(\"{0:D3} {1}\", 1.5e-3f, 'c') + '\\u0041' + 10UL + 0.5m;\n",
        "            Texture.Create(TextureType.Cube, 1_000);\n",
        "            if (a is int n && b as string != null) { return; } else if (x) y++; else z--;\n",
        "            foreach (var (k, v) in dict) { switch (k) { case 1: case Kind.A when v > 0: break; default: goto done; } }\n",
        "            for (int i = 0; i < 10; i++) while (true) do { } while (false);\n",
        "            try { throw new InvalidOperationException(nameof(x)); }\n",
        "            catch (Exception e) when (e.Message != null) { }\n",
        "            finally { lock (o) { } }\n",
        "            using (var r = new StreamReader(p)) { }\n",
        "            Func<int, int> sq = x => x * x; var t = (1, 2); (int q, string w) = (1, \"\");\n",
        "            var list = new List<int> { 1, 2 }; var anon = new { A = 1, B = \"b\" };\n",
        "            var arr = new int[] { 1 }; int? m = null; var c = (Foo)obj; checked(x + 1);\n",
        "            var q2 = from c in list where c > 1 select c;\n",
        "            yield return default(T); typeof(List<>); unsafe { int* p = &x; }\n",
        "        done:\n",
        "            return await Task.FromResult(new List<int>());\n",
        "        }\n",
        "    }\n",
        "    public enum Color : byte { Red = 1, Green, }\n",
        "    public delegate void Handler<T>(object sender, T args);\n",
        "    interface IBaz { void Do(); }\n",
        "    public readonly ref struct Span2 { }\n",
        "}\n",
    );
    readings("csharp", Lang::CSharp, text);
}

/// Go's readings (ADR-40): a `//go:` line's annotation, a template in a string, a raw string across
/// lines, a call in parentheses, `make`'s type argument, a method's receiver, embedded types and
/// tags, `iota`, a type switch, Unicode digits.
#[test]
fn go() {
    let text = concat!(
        "//go:build linux && !cgo\n",
        "// Package x does things.\n",
        "package x\n",
        "\n",
        "import (\n",
        "\t\"fmt\"\n",
        "\tstr \"strings\"\n",
        ")\n",
        "\n",
        "//go:generate stringer -type=Op\n",
        "type Op int\n",
        "\n",
        "const (\n",
        "\tA Op = iota // first\n",
        "\tB, C\n",
        "\t_ = 1 << 2\n",
        ")\n",
        "\n",
        "var (\n",
        "\tm   = map[string][]*Op{\"a\": nil}\n",
        "\tch  chan<- struct{}\n",
        "\tfn  func(int, ...string) (bool, error)\n",
        ")\n",
        "\n",
        "type (\n",
        "\tPair[K comparable, V any] struct {\n",
        "\t\tKey K `json:\"key\"`\n",
        "\t\tVal V /* the value */\n",
        "\t\tio.Reader\n",
        "\t\t*Embedded\n",
        "\t}\n",
        "\tAlias = Pair[string, int]\n",
        "\tI     interface {\n",
        "\t\tfmt.Stringer\n",
        "\t\tRead(p []byte) (n int, err error)\n",
        "\t\tClose() error\n",
        "\t}\n",
        ")\n",
        "\n",
        "func (p *Pair[K, V]) Swap(a, b int, rest ...float64) (r Pair[V, K]) {\n",
        "\tx, y := 0x1F, 0o17i + 1.5e-3 + .5 + 0x1p-2 + 089 + 1_000 + '\\n' + '\\x41' + 'é'\n",
        "\tx &^= y; x <<= 1; x >>= 2; ok := x != y && !(x <= y) || x >= y\n",
        "\ts := \"%5.2f %[1]q %% {{.Name | printf \\\"%v\\\" | html}} \\u00e9\\t\" + `raw {{ $v := .X }}\n",
        "still raw %d`\n",
        "\tv := make([]map[string]int, 3); w := new(Pair[int, int]); n := len(v) + cap(v)\n",
        "\tswitch t := any(v).(type) { case int, string: fallthrough; default: _ = t }\n",
        "\tfor i := range v { if i > 0 { continue } else { break } }\n",
        "\tgo func() { defer close(ch2) }(); select { case <-done: return }\n",
        "\tf := func(a int) int { return a * 2 }; _ = (f(1)); goto end\n",
        "end:\n",
        "\tfmt.Println(str.ToUpper(\"x\"), int64(x), []byte(s), true, false, nil, ٣, x.y.z)\n",
        "\tvar q struct{ a, b int }; var e error = nil; const k, l = 1, 2\n",
        "\tm := map[string]\n",
        "\treturn\n",
        "}\n",
        "\n",
        "// X-168: Go's readings where bat's grammar has none or derails\n",
        "func Map[T any, U comparable](xs []T, f func(T) U) (out []U) { return }\n",
        "type Num interface { ~int | ~float64 }\n",
        "func max(a, b int) int { x := y[0] * z; return min(a, b) }\n",
        "func (c *conn) close(done chan<- os.Signal) { clear(c.m); rune, n := 'x', 1 }\n",
        "func t(v any) { switch v.(type) { case *pkg.T, []byte, nil: } }\n",
        "var tmpl = \"{{ if eq .A \\\"x\\\" }}y{{ end }}\" + \"50% off %d %z \\q\"\n",
        "var after = []pkg.T{{A: 1}}\n",
        "var unclosed = \"no end\n",
        "var next = 2\n",
    );
    readings("go", Lang::Go, text);
}

/// Python's readings (X-162, a scanner of ada's own): docstrings (any quote), decorators with and
/// without a call and over lines, dicts, sets and tuples, f-strings with a conversion, a format
/// spec and a nested replacement, PEP 701's quotes and lines in a field, a t-string, regexes at
/// `re`'s calls (raw and cooked) and `match=`, a raw string read as a regex where `re` would take
/// it and not where it wouldn't (a path), SQL by its uppercase keyword and by an execute-like
/// call's first argument (a lone keyword not), printf, strftime and `str.format` placeholders,
/// py2 numbers, a line continuation, `print` as a statement and as a call, PEP 695's type
/// parameters and `type`, `match`/`case`, `except*`, keyword arguments, lambdas' parameters.
#[test]
fn python() {
    let text = concat!(
        "#!/usr/bin/env python3\n",
        "\"\"\"A module's docstring, \\N{BULLET} \\x41.\"\"\"\n",
        "from __future__ import annotations\n",
        "from .pkg import (a as b, c)  # names\n",
        "import os.path, re\n",
        "\n",
        "@dataclass\n",
        "@app.route(\"/x/<id>\", methods=['GET', \"POST\"])\n",
        "class Point(Base, metaclass=ABCMeta):\n",
        "    '''Raw: \\n stays.'''\n",
        "    x: int = 0\n",
        "    MAX_SIZE = 0x1F + 0o17 + 0b101 + 017 + 10L + 1_000j + .5e-3 + 1.\n",
        "\n",
        "    async def go(self, a, /, *args, b: str = \"x\", **kw) -> dict[str, int]:\n",
        "        global count; nonlocal_ = lambda x, *y: x + y\n",
        "        d = {k: v for k, v in kw.items() if k != 'z'}; s = {1, 2}; t = (1, 2)\n",
        "        e = {'a': 1, **d}; f = {*s}; g = [*t]; h = {}; i = ()\n",
        "        msg = f\"{a!r:>{width}} {b=} {{literal}} {x['k']}\" + rf'\\d{{2}}{a}\\w+'\n",
        "        rx = re.compile(r\"^(?P<name>[a-z_]\\w*)\\s*(?:=|:)\\s*(?#c)(.+?)$\", re.I)\n",
        "        sql = \"\"\"\n",
        "            SELECT a.id, COUNT(*) FROM t AS a -- the rows\n",
        "            WHERE a.name = '%s' AND b IS NOT NULL ORDER BY 1 DESC\n",
        "        \"\"\"\n",
        "        old = \"%(name)-10s %5.2f %%\" % vars() + \"{0:>{1}} {name!s}\".format(1, 2)\n",
        "        when = time.strftime('%Y-%m-%d %-H') + b'\\x00\\777' + u'\\u00e9'\n",
        "        print >> sys.stderr, \"x\"\n",
        "        print(x, end=\"\")\n",
        "        x = y if z else \\\n",
        "            \"\"\"not a docstring\"\"\"\n",
        "        with open(p) as fh, lock: pass\n",
        "        try:\n",
        "            yield from gen()\n",
        "        except (KeyError, ValueError) as err:\n",
        "            raise RuntimeError(\"x\") from err\n",
        "        finally:\n",
        "            return await x[1:2], ..., None, __name__, __init__\n",
        "    for i in range(10): del i\n",
        "    while not done: break\n",
        "def first[T: (int, str), *Ts](xs: list[T], /, *, key=lambda v, w=1: v) -> T:\n",
        "    'A docstring in single quotes.'\n",
        "    type Pair[K] = tuple[K, K]\n",
        "    match xs:\n",
        "        case [x, *rest] if x:\n",
        "            pass\n",
        "        case _:\n",
        "            pass\n",
        "    match = re.match(r\"(?P<n>\\w+)=(?P=n)\", s) or re.compile(\"\\\\d+\")\n",
        "    verbose = re.compile(r\"\"\"\n",
        "        \\d+  # digits\n",
        "        x    # it's\"\"\", re.X)\n",
        "    path, tex = r\"C:\\Users\\x\", r\"$\\mathrm{d}x$\"\n",
        "    cur.execute(\"select a from t where b = %(b)s\", {\"b\": 1})\n",
        "    methods = (\"DELETE\", \"GET\")\n",
        "    msg = f\"{x[\"k\"]!r:>{w}} {y = }\" + t\"{z}\"\n",
        "    with pytest.raises(ValueError, match=r\"bad \\d+\"):\n",
        "        pass\n",
        "    try:\n",
        "        pass\n",
        "    except* OSError as eg:\n",
        "        raise\n",
        "@pytest.mark.parametrize(\n",
        "    \"a\", [1, 2],\n",
        ")\n",
        "def test(a): assert a\n",
    );
    readings("python", Lang::Python, text);
}

/// Lua's readings (X-098, a scanner of ada's own): long brackets with levels across lines, every
/// escape and a `\z` escape's spaces across a line, hex floats, a function's dotted name and
/// method, metamethods as keys and properties, the builtin modules' members, labels, a keyword in a
/// function's parameters.
#[test]
fn lua() {
    let text = concat!(
        "#!/usr/bin/env lua\n",
        "--[==[ a long comment\n",
        "]] still ]==] local M = {}\n",
        "local mt = { __index = M, __call = function(self, ...) end, __mode = 'k' }\n",
        "function M.util:run(a, b, ...) -- the method\n",
        "  local s = 'a\\n\\x41\\65\\u{48}\\q' .. \"b\\z   \n",
        "     c\" .. [[x]] .. [=[y\n",
        "]]z]=]\n",
        "  for i = 1, #a do print(a[i], string.format('%d', math.pi), io.stdout) end\n",
        "  for k, v in pairs(t) do if k ~= nil and not v then goto skip elseif x then else end end\n",
        "  ::skip:: while x >= 0x1p4 + 0xA.8 + 1e-3 + .5 + 0xff do x = x // 2 >> 1 end\n",
        "  repeat local y <const> = (a, b) until y == false\n",
        "  self.x.__index = function() return self, _G, _VERSION, true end\n",
        "  t[1]:m{1, [2] = 3; x = f\"s\"}; f[[long]] f'q' (g)(h)\n",
        "  return setmetatable({}, mt), coroutine.wrap(f), utf8.charpattern, x.__metatable\n",
        "end end\n",
        "local f = function(a, end) return a end\n",
    );
    readings("lua", Lang::Lua, text);
}

/// Common Lisp's readings (X-006): every declaration and the frames it sets up, a class's parents
/// and a struct's options, `let`'s, `flet`'s and `macrolet`'s bindings, `declare`'s specifiers,
/// `loop`'s keywords and builtins, `(quote …)` and `'(…)`, namespaces before a head, `|…|` symbols,
/// annotations, every `#` macro, numbers of every base, format directives, nested block comments
/// across lines, a stray `)` and `|#`, parens by depth (X-030), backslashes in symbols as the Lisp
/// reader reads them (G-001).
#[test]
fn lisp() {
    let text = concat!(
        ";;; -*- lisp -*-\n",
        "(defun foo (x &optional (y 2) &rest r) \"Doc ~a~% ~2,'0d ~:@r ~10,2f ~5$\" (car x))\n",
        "(defmacro m (a &body b) `(progn ,a ,@b))\n",
        "(defclass c (pkg:a b) ((s :initarg :s)))\n",
        "(defstruct (pt (:conc-name pt-)) x y) (deftype ty (&optional n) 'integer)\n",
        "(defvar *v* nil) (defparameter *p* t) (defconstant +c+ 3.5d0)\n",
        "(let ((a 1) b) (declare (ignore b) (type fixnum a)) (flet ((f (z) z)) (f a)))\n",
        "(macrolet ((mm (q) q)) (labels ((g () 1)) (g)))\n",
        "(defmethod run :around ((o c) n) (call-next-method))\n",
        "(loop named outer for i from 0 below 10 with s = 0 collect (1+ i) into xs\n",
        "      finally (return xs))\n",
        "(dolist (e l) (dotimes (i 3) (do ((k 0 (1+ k))) ((> k 2)) (print k))))\n",
        "(cl:defun g () (quote (a (b c))) '(d e) 'f #'car #'(lambda (q) q) #'+)\n",
        "(make-pt :x 1) (set! a 1) (null? a) (foo-p a) (|f| x) (when (eq a b) (return-from g))\n",
        "#| block #| nested |# still\n",
        "   comment |# (if t nil) #\\Space #\\a #\\( #2\\x #+sbcl :a #-(or a b) b #. x #:g\n",
        "#1=(a . #1#) #(1 2) #3(a) #*1010 #b101 #B-1/10 #o17 #x1F #16rFF #3r12 #c(1 2)\n",
        "#p\"/tmp/x\" #s(pt :x 1) #2A((1 2)) #a #< 1.5 .5 1. 1/2 -3 +4 1e10 12.x 1.2.3\n",
        "+a+b+ *print-base* array string true false keyword:k :key ::k |a b| &x |#\n",
        "(*x* 1) (&rest) ('a) (t) (:k) (1 2) (\"s\") () (:a . b))\n",
    );
    readings("lisp", Lang::Lisp, text);
}

/// Clojure's readings (X-006): every head (`def…` as a prefix, `defprotocol`, `definterface`,
/// `deftype`, `defrecord`, `defmethod`, `reify`, `proxy`, `extend-*`, `fn`, `declare`) and the
/// tails they set up, the reader macros and dispatch (`#_`, `##Inf`, tagged literals, `#?`, `#:`),
/// metadata, characters, keywords, every number and its suffixes, strings across lines, comments
/// and commas, stray closers, delimiters by depth (X-030).
#[test]
fn clojure() {
    let text = concat!(
        "#!/usr/bin/env bb\n",
        "(in my.app (:require [clojure.string :as str])) ; c\n",
        "(defn- f \"doc\" [x & ys] {:pre [(valid x)]} (str/join \",\" ys))\n",
        "(def ^:private x 1) (def ^{:a 1} y 2N) (default z)\n",
        "(defprotocol P (m [this] \"doc\") (n [this a]))\n",
        "(definterface I (go [])) (deftype T [a] P (m [_] a)) (defrecord R [a b])\n",
        "(defmethod mm :k [x] x) (reify P (m [_] 1)) (proxy [Object] [] (toString [] \"s\"))\n",
        "(extend-protocol P String (m [s] s)) (extend-type T P (m [_] nil))\n",
        "(fn [x] x) (fn* [y] y) (fn name [z] z) (declare a b) (nil 1) (true) (f / 2)\n",
        "[1 -2 +3 012 1N 0x1F 0XffN 2r101 36rZZ 1/2 1.5 1.5e10 1e5 1M 1.5M 1. 1# x# x']\n",
        "{:k 'q `r ~s ~@t @u ::v :a/b \\a \\newline \\( #_ (skip) ##Inf ##-Inf #inst \"2020\"}\n",
        "#{1 2} #(g % 1) #?(:clj 1 :cljs 2) #?@(:clj [1]) #:a{:b 1} #'var , \"multi\n",
        "line\" \"esc\\\"aped\" ) ] } (h [a 1] a)\n",
    );
    readings("clojure", Lang::Clojure, text);
}

/// SQL's readings (ADR-40, X-124): `create`'s name, `comment on … is`, `alter`, the types' sizes
/// and time zones, `is not null`, the multi-word DML, quotes doubled and escaped, interpolation,
/// `%{}` and `%r{}`, a block comment's `*` lines, `#` and `--` comments. The dialects' words,
/// variables and dollar quotes are pinned in ada-parse's `sql` tests.
#[test]
fn sql() {
    let text = concat!(
        "-- schema\n",
        "CREATE OR REPLACE FUNCTION s.\"f\"(a int)\n",
        "CREATE UNIQUE INDEX\n",
        "  idx;\n",
        "create table `t` (id bigint primary key, n varchar(255) not null,\n",
        "  p numeric(10,2) default 0, d timestamp(3) with time zone, c character varying(10),\n",
        "  x double precision, y bit varying(3), z var char(2), f float(8),\n",
        "  FOREIGN KEY (a) REFERENCES u(id) ON DELETE CASCADE, CHECK (n <> ''));\n",
        "DROP VIEW x;\n",
        "ALTER TABLE t COMMENT ON COLUMN a.b IS 'x';\n",
        "  COMMENT ON TABLE t IS 'it''s \\'q\\'';\n",
        "/* block\n",
        " * star\n",
        " */ SELECT DISTINCT a.b, count(*), COUNT (x), counter(y), current_user, lower(n)\n",
        "FROM t NATURAL LEFT OUTER JOIN u INNER JOIN v USING (id) # mysql\n",
        "WHERE x IS NOT NULL AND y not null OR z IS null AND q <=> 1 AND r != 2 || 'a'\n",
        "GROUP BY a ORDER  BY b DESC LIMIT 10 UNION ALL SELECT TOP 5 * FROM w;\n",
        "INSERT IGNORE INTO t VALUES (1, \"a\"\"b #{x} c\", %{p #{q} r}, %r{s}, ());\n",
        "BEGIN WORK; START TRANSACTION; GRANT WITH GRANT OPTION; REVOKE; COMMIT;\n",
        // a fraction or an exponent (`1.5`, `1e3`) reads as one number, bat's as two or
        // none: ada-parse's `decimals_and_exponents` (X-008)
        "SELECT 1 AS one, true, FALSE, 12ab, ٣, x.y.z ASC;\n",
        // what the dialects read differently (X-228)
        "SELECT 'C:\\Backup\\', 'it\\'s', \"a\\\"b\", q'[it's]', a #>> '{b}', b <#> c, serial#, [#t].x;\n",
        "CREATE VIEW v AS /* a /* nested */ comment */ SELECT #t.id FROM #t;\n",
    );
    readings("sql", Lang::Sql, text);
}

/// PowerShell's readings (ADR-40): `#requires` with a hashtable, `using namespace`, a block
/// comment's docs, `function` with a scope, attributes and their parameters, types, commands with a
/// path before them, every variable form, operators after `-`, numbers with suffixes and units,
/// strings with escapes and interpolation, here-strings, `--%`, `class`, `%` and `?`, dot-sourcing,
/// a range, a type's name after a digit.
#[test]
fn powershell() {
    let text = concat!(
        "#requires -Version 5.1 -Modules @{ ModuleName = 'x'; RequiredVersion = '1.0' }\n",
        "using namespace System.IO.\n",
        "<# .SYNOPSIS\n",
        "  Does x.\n",
        ".PARAMETER Name\n",
        "  The name.  #> <# .NOTES\n",
        "#>\n",
        "function global:Get-Thing {\n",
        "    [CmdletBinding(SupportsShouldProcess = $true)]\n",
        "    param([Parameter(Mandatory, Position=0)][ValidateSet('a', 'b')][string[]] $Name, [int]$N = 0x1FUL)\n",
        "    begin { $ErrorActionPreference = 'Stop' } process {\n",
        "        Get-ChildItem C:\\x\\Get-Foo.ps1 -Path $env:TEMP 2>&1 | ForEach-Object { $_.FullName } | Where-Object Length -gt 10mb\n",
        "        $h = @{ 'k' = 1; Name = \"a $x `n $($y.z) `u{1F600} `u{ \"\"q\"\" ${env:path}.Length\" }; $a = @(1, 2..3, -.5, 1.5e3d, 1e1, _)\n",
        "        $s = @\"\n",
        "text $v `t $(Get-Date) \"\" ${global:x}\n",
        "\"@\n",
        "        $t = @'\n",
        "raw $v ''\n",
        "'@\n",
        "        if ($global:x -is [string] -and -not $script:y.Count -ceq 1 -or $z -bxor 2) { cmd.exe /c x --% raw %PATH% } elseif ($?) { return $null } else { throw }\n",
        "        $x.foreach({ $PSItem }) ; $y | % { $_ } ; x.% foo ; 'it''s' + \u{2018}smart\u{2019} -f $Host.UI.RawUI\n",
        "    }\n",
        "}\n",
        "class Foo : Bar { hidden static [string] $Name }  # done ## x `\n",
        "filter f { $input }; .\\x.ps1 ; . $p; [System.IO.File]::Exists($p) ; [2abc] ; a2>> b ; \"x `\n",
        "y\"\n",
    );
    readings("powershell", Lang::PowerShell, text);
}

/// JavaScript's readings (X-058's scanner, of ada's own): a shebang, labels and quoted keys with
/// functions and arrows, classes with properties, static and async methods, an object's accessor,
/// prototype assignments, a regex after `(` and `=` but a division after a name, a template with a
/// substitution, escapes and a line continuation, JSX across lines with attributes, entities and
/// expressions, Flow annotations, `-Infinity`, hex, octal and legacy octal numbers, `{{`, `switch`
/// and `for`, a constructor, node's and the console's objects, `<!--` and a line's `-->`.
#[test]
fn javascript() {
    let text = concat!(
        "#!/usr/bin/env node\n",
        "/** The module. */\n",
        "import React, { useState } from 'react'; // a comment\n",
        "export default class Foo extends Bar {\n",
        "  static async *load(id, ...rest) { await fetch(`/api/${id}?q=${rest[0]}`); }\n",
        "  static count = 0\n",
        "  state = { open: false, 'quoted': \"x\\ty\\u00e9\" }\n",
        "  @observable value: string = 'v'\n",
        "  render() {\n",
        "    const { a, b } = this.props, n = a ?? b ?? 1;\n",
        "    return (\n",
        "      <div className=\"box\" onClick={() => this.toggle(n)}>\n",
        "        &amp; {n > 1 && <Item key={n} label='one' />}\n",
        "      </div>\n",
        "    );\n",
        "  }\n",
        "}\n",
        "Foo.prototype.reset = function reset() { this.n = 0x1F + 0o17 + 07 + 1e-3 + -Infinity; };\n",
        "Foo.prototype.add = (a, b = 2) => a + b;\n",
        "const re = /abc/gi, half = total / 2, ok = re.test(s) && !(x instanceof Y);\n",
        "const obj = {\n",
        "  get size() { return this.items.length; },\n",
        "  method: function (x) { return typeof x === 'number'; },\n",
        "  arrow: async (y) => y * 2,\n",
        "  'key': value,\n",
        "  [computed]: null,\n",
        "};\n",
        "switch (kind) { case 'a': break; default: console.log(process.env.HOME); }\n",
        "for (let i = 0; i < 10; i++) { module.exports[i] = new Map(); }\n",
        "const s = \"line \\\n",
        "next\"; const t = `multi\n",
        "line ${ {{ }} }`;\n",
        "function* gen(a: number, b?: string) { yield* other(); }\n",
        "if (x) { throw new TypeError('bad'); } else { debugger; }\n",
        "<!-- legacy\n",
        "-->\n",
        "const Box = styled(Base).attrs({ role: 'x' })`\n",
        "  color: ${(p) => p.c}; &:hover { top: 0 }\n",
        "  ${({ on }) => on && css`margin: 0;`}\n",
        "`, fade = keyframes`from { opacity: 0 }`, q = gql`{ a }`;\n",
    );
    readings("javascript", Lang::JavaScript, text);
}

/// TypeScript's readings (X-091's scanner, of ada's own): declarations of every kind (interfaces,
/// type aliases with conditional, mapped and template literal types, enums, namespaces, abstract
/// classes with modifiers, decorators, overloads, accessors and index signatures), generics in
/// calls and arrows, the `<T>x` cast, `as const`, optional chaining, destructuring, a `const` at a
/// line's end, JSDoc with types, a regex with groups and classes, templates with a tag, scrambled
/// lines, and objects nested past the 28 levels a state keeps.
#[test]
fn typescript() {
    let mut text = String::from(concat!(
        "/// <reference path=\"./types.d.ts\" />\n",
        "import type { A, B as C } from './a';\n",
        "import * as fs from 'fs';\n",
        "export interface Point<T extends number = number> { readonly x: T; y?: T; [key: string]: unknown }\n",
        "type Maybe<T> = T extends null | undefined ? never : T;\n",
        "type Keys = { [K in keyof Point as `get${Capitalize<K&string>}`]: () => Point[K] };\n",
        "export enum Color { Red = 1, Green = 'g', ['Blue'] }\n",
        "declare namespace NS { export const v: number; }\n",
        "/**\n",
        " * Makes one.\n",
        " * @param {string} name - the name\n",
        " * @returns {Promise<Foo>} the one\n",
        " * @example\n",
        " * make('a');\n",
        " */\n",
        "@Component({ selector: 'app' })\n",
        "export abstract class Foo<T> extends Base<T> implements I {\n",
        "  private static readonly count: number = 0;\n",
        "  #secret = 1;\n",
        "  constructor(public name: string, protected opts?: Options) { super(); }\n",
        "  get size(): number { return this.items?.length ?? 0; }\n",
        "  abstract run(): void;\n",
        "  async *load<U>(id: U, ...rest: unknown[]): AsyncGenerator<U> { yield* other<U>(id); }\n",
        "  handler = (e: Event): void => { console.log(e.target as HTMLElement); };\n",
        "}\n",
        "function over(a: string): string;\n",
        "function over(a: any) { return <string>a; }\n",
        "const { a, b: [c, d] } = obj, n = a! + 0x1F + 1_000n;\n",
        "const pick = <T, K extends keyof T>(o: T, k: K): T[K] => o[k];\n",
        // a regex's body is ECMAScript's grammar's since phase 4 (ada-parse's `typescript`
        // tests), not bat's TypeScript's: these few tokens color alike in both
        "let re = /x+$/gi, half = total / 2;\n",
        "const tag = html`<p>${name}</p>`, plain = `a ${b ? 'c' : \"d\"}`;\n",
        "const conf = { mode: 'x', list: [1, 2] } as const;\n",
        "const\n",
        "  late = typeof window !== 'undefined' && window instanceof Object;\n",
        "for (const [k, v] of Object.entries(map)) { if (k in v) continue; }\n",
        "switch (kind) { case 'a': break; default: throw new Error(`bad ${kind}`); }\n",
        "export default async function main(): Promise<void> { await Promise.all([]); }\n",
        // corners met in scrambled input
        "interface I { a : () => void; b? : () => void; c: () => void }\n",
        "import type = x;\n",
    ));
    // objects nested past 28 frames: the bottom ones dropped between lines
    text.push_str("const deep = {\n");
    for _ in 0..30 {
        text.push_str("key: {\n");
    }
    for _ in 0..30 {
        text.push_str("},\n");
    }
    text.push_str("};\n");
    text.push_str(
        "const B = styled.button<{ $on: boolean }>`color: ${(p) => (p.$on ? 'red' : 'blue')};`;\n",
    );
    text.push_str("static styles = css`:host { display: block; }`;\n");
    readings("typescript", Lang::TypeScript, &text);
}

/// TSX's readings (TypeScript's scanner with JSX): elements with and without attributes, components
/// with namespaces and type arguments, entities in children and in attribute strings, expressions
/// as children and values, a generic arrow `<T,>` that is no function for a name, and `<T extends
/// …>` that is.
#[test]
fn tsx() {
    let text = concat!(
        "import React from 'react';\n",
        "export const List = <T,>({ items }: Props<T>) => (\n",
        "  <ul className=\"list\" data-n='1 &amp; 2'>\n",
        "    {items.map((item, i) => <Item<T> key={i} value={item} />)}\n",
        "    <svg:rect width={10} /> &copy; &#169; &#xA9; & more\n",
        "    <></>\n",
        "  </ul>\n",
        ");\n",
        "const pick = <T extends object>(o: T) => o;\n",
        "function App(): JSX.Element {\n",
        "  return <Layout.Main title={`a ${b}`} {...rest}>\n",
        "    <p>text</p>\n",
        "  </Layout.Main>;\n",
        "}\n",
        "const ns = <svg:>y</svg:>;\n",
        "const G = createGlobalStyle`body { margin: 0 }`;\n",
    );
    readings("tsx", Lang::TypeScriptReact, text);
}

/// CSS's readings (ADR-40's phase 6): every at-rule and its prelude, a comment across lines,
/// selectors with custom elements, classes, ids, pseudo elements and classes and their functions,
/// attribute selectors with a namespace and a flag, combinators bad and good; properties with
/// vendor prefixes, custom and deprecated ones, `font`'s unquoted names; the functions' groups,
/// numbers of each type with units, colors, constants, strings with escapes and an escaped newline,
/// unicode ranges, `!important` and `progid`.
#[test]
fn css() {
    let text = concat!(
        "@charset \"utf-8\"; x\n",
        "@import url(\"a.css\") screen and (orientation: landscape);\n",
        "@namespace svg url(http://www.w3.org/2000/svg);\n",
        "@custom-media --narrow (max-width: 30em);\n",
        "/* a comment\n",
        " * across lines */\n",
        "@media only screen and (-webkit-min-device-pixel-ratio: 2), print and (aspect-ratio: 16/9) {\n",
        "  my-element > .btn-primary:hover::before, a[href$=\".pdf\" i] ~ #main *, svg|rect >>> b {\n",
        "    -webkit-transition: opacity .3s ease-in-out, transform 0.5s cubic-bezier(.17, .67, .83, .67);\n",
        "    --main-color: #ffcc00aa; var-x y; color: var(--main-color, red) !important;\n",
        "    font: italic bold 12px/30px Georgia, \"Times New Roman\", serif;\n",
        "    background: url(img.png) no-repeat, linear-gradient(to right, rgba(0, 0, 0, .5) 0%, #fff 100%);\n",
        "    grid-template-columns: repeat(auto-fill, minmax(100px, 1fr)) [line-a] auto-flow;\n",
        "    transform: translateX(-10%) rotate(45deg) scale(1.5) translateZ(0.5px); width: calc(100% - (2 * 1.5em));\n",
        "    content: \"\\201C x \\\"\" attr(data-x px, 1); filter: blur(10) progid:DXImageTransform.Microsoft.gradient(startColorstr='#80000000');\n",
        "    list-style: decimal-leading-zero; counter-reset: c 1; content: counter(c, upper-roman) counters(c, \".\", lower-alpha);\n",
        "    margin: 0 auto -1.5e2px +2em; z-index: 10; line-height: 1.5; color: CurrentColor; outline: 1px solid aliceblue;\n",
        "    content: 'a\\\n",
        "b';\n",
        "  }\n",
        "  li:nth-child(2n + 1):not(.a, :first-child) { clip: rect(0, auto, 1px, 2px) }\n",
        "}\n",
        "@font-face { font-family: \"X\"; src: local(Arial), url(x.woff2) format(\"woff2\"); unicode-range: U+0025-00FF, u+4??; }\n",
        "@keyframes spin { from { transform: rotate(0deg) } 50% { opacity: .5 } to { transform: rotate(1turn) } }\n",
        "@-webkit-keyframes a, b { }\n",
        "@supports (display: grid) and (not (display: inline-grid)) { .x { display: grid } }\n",
        "@page :first { margin: 1in }\n",
        "@counter-style thumbs { system: cyclic; symbols: \"x\"; }\n",
        "@document url(http://x), url-prefix(y), domain(z), regexp(\"a\") { b { c: d } }\n",
        "div.a#b, h1 + p, clipPath, :root, ::-moz-selection, :lang(en), :drop(active) { -moz-box-sizing: border-box; }\n",
        "@tailwind base; .é-x { top: 5q; transition: all 200ms steps(4, jump-end); color: hsl(120deg, 50%, 50%) }\n",
        "@layer reset, base;\n",
        "@layer base {\n",
        "  .card { color: oklch(70% 0.1 200 / 50%); &:hover { color: color-mix(in srgb, red 50%, blue) }\n",
        "    > p { margin-inline: clamp(1rem, 2.5vw + 1rem, 3rem) } .x & { top: 0 }\n",
        "    a:focus{top:0}b{width:1px} @media (width >= 600px) { padding: 2px } --theme: { a: b };\n",
        "  }\n",
        "}\n",
        "@container sidebar (inline-size > 30em) and style(--on: true) { .c { container-type: inline-size } }\n",
        "@property --angle { syntax: '<angle>'; inherits: false; initial-value: 0deg; }\n",
        "@scope (.card) to (.content) { :scope > img { aspect-ratio: 16 / 9 } }\n",
        "@starting-style { DIV:has(> img), *|*, [lang|=en], [data-x=y s] { opacity: 0 } }\n",
    );
    readings("css", Lang::Css, text);
}

/// SCSS's readings (CSS's scanner with Sass's, X-149): the front matter's YAML, `//` comments,
/// variables (namespaced, declared, set in a module, with flags), maps with keys of both kinds,
/// interpolation in selectors (a name it breaks going on after it), property names, custom
/// properties, strings, URLs and values, every Sass at-rule with its prelude, mixins with
/// parameters and includes with arguments and `using`, `&` and its suffixes, placeholders, nested
/// properties, Sass's functions and custom ones, `if(`'s `;`, operators and a sign's two readings,
/// the CSS at-rules in SCSS's form, css-modules, a property bat's list lacks.
#[test]
fn scss() {
    let text = concat!(
        "---\n",
        "title: x\n",
        "---\n",
        "@use \"sass:math\" as m;\n",
        "@use \"a\" as *; @forward \"b\" show f, $g; @use \"c\" with ($d: 1);\n",
        "@import \"x\", url(y) screen; @import (reference) \"z\";\n",
        "// a line comment\n",
        "$map: (key: 1px, 'k2': (a: #fff, $v: red), b: math.$pi) !default;\n",
        "$x: 10px - 2 * 3 / 4 !global;\n",
        "@mixin m($a, $b: 10px) { width: $a + $b; @content; }\n",
        "@function f($x) { @return math.div($x, 2) * 1%; }\n",
        "@each $k, $v in $map { .icon-#{$k} { color: map-get($map, $k); } }\n",
        "@for $i from 1 through 3 { .m-#{$i} { margin: #{$i * 4}px -2px; } }\n",
        "@if $a == b and not $c { @warn \"w #{$d}\"; } @else if $a != c { @debug $x; } @else { @error 'e'; }\n",
        "@while $i > 0 { $i: $i - 1; }\n",
        "%ph { a: b; } .a { @extend %ph; @extend .b !optional; }\n",
        ".btn, #id > a:hover::before, my-el:not(.x, y), &__el, & + &, [data-x=\"y\" i] {\n",
        "  @include ns.mx(1px, $b: 2) { c: d; }\n",
        "  @include bp(md);\n",
        "  font: { family: \"X\", sans-serif; size: 12px; }\n",
        "  border: { top-width: 1px; }\n",
        "  margin-#{$side}: 0; --#{$v}: 1; --custom: #{$z};\n",
        "  -webkit-transition: opacity .3s, transform 0.5s cubic-bezier(.17, .67, .83, .67);\n",
        "  background: url(#{$p}/img.png) no-repeat, linear-gradient(to right, rgba($c, .5) 0%, darken($c, 10%) 100%);\n",
        "  width: calc(100% - #{$gutter}) clamp(1px, 2vw, 3px); color: Red; content: \"a#{$b}c\\\"\" + d;\n",
        "  transform: translate(-50%, 1px) rotate(45deg); grid: repeat(auto-fill, minmax(10px, 1fr)) / auto;\n",
        "  @at-root .x { y: z; }\n",
        "}\n",
        "@media screen and (min-width: $bp) and (orientation: landscape), print { .p { q: r } }\n",
        "@keyframes #{$n} { from { a: b } 50% { c: d } to { e: f } }\n",
        "@supports (display: grid) and (not (x: y)) { .s { t: u } }\n",
        "@font-face { src: url(x.woff2) format(\"woff2\"); } @charset \"utf-8\";\n",
        "@page :first { margin: 1in } @counter-style thumbs { system: cyclic; }\n",
        ":export { primary: $primary; } :global(.g) { h: i }\n",
        "a { b: if(true, null, false) nth($l, 1) e(\"x\") my-fn(1) ns.fn(2) 1px+2px; }\n",
        ".btn-#{$c}-lg, .#{$a}#{$b}x-#{$d}-y, #{$parent}--mod, %ph-#{$p} { a: b; }\n",
        ".c { --#{$p}gap: 1; gap: var(--#{$p}gap) var(#{$p}gap); bg: url(#{$u}/i.png) url($v); }\n",
        ".d { inset-inline: 0; top: -10px; m: 10px -5px (1)-2; @include x using ($e) { f: $e; } }\n",
        "@media #{$mq} { .e { w: if(sass($m): 2; else: 1); } }\n",
        "@use 'cfg' as c; c.$x: 1; .f { @include c.mx; g: color-mix(in srgb, red, $h...); }\n",
    );
    readings("scss", Lang::Scss, text);
}

/// HTML's readings, with CSS's and JavaScript's scanners for what HTML embeds (ADR-40's phase 6):
/// the doctype with its external id and internal subset, `<?xml`, comments good and bad, CDATA,
/// every tag list and its end, custom tags with bad characters, attributes of each kind with
/// quoted, unquoted and bad values, character references, `<style>` and `<script>` of each type
/// with their closing tags (`</style >` a tag to its `>`), `style="…"` and `on…='…'`; each embed
/// ended where a browser ends it (X-120): a script at its first `</script`, a style at its first
/// `</style`, an attribute's value at its quote, wherever they stand (a `//` or `/* */` comment, a
/// string, a template, a regex and its class, `\'`), not at `</scripts>`.
#[test]
fn html() {
    let text = concat!(
        "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0//EN\" 'x.dtd' [ <!-- s --> ]>\n",
        "<?xml version=\"1.0\" encoding='utf-8'?>\n",
        "<!doctype html><!-- a <!-- b --!> c --> <!--> x --> <![CDATA[ <b> ]]> <>\n",
        "<html lang=en><head><meta charset=\"utf-8\"><title>T &amp; &#169; &#x1F600; &x</title>\n",
        "<link rel=stylesheet href='a.css'/><base href=/x/></head>\n",
        "<body class=\"a b\" id='main' data-x=\"1\" hidden><div><p>x<br/><hr/><HR>\n",
        "<form action=\"/go\"><fieldset><input type=text value=\"a&quot;b\" disabled/><button>b</button>\n",
        "<a href=\"#x\" a\"b=1 c=d\"e`f<g>l</a><table><tr><td>1</td></tr></table></fieldset></form>\n",
        "<my-el foo=bar></my-el><x-É-Y.z\\.w></x-É-Y.z\\.w><foo:bar baz='1'/></foo:bar><svg-x/>\n",
        "<span style=\"color: red; font-family: Arial\" onclick=\"go(1); return false\">s</span>\n",
        "<style type=\"text/css\" media=print>\n",
        "  body > .a::before { color: #fc0; margin: 0 -1em; }\n",
        "  /* c */ @media (min-width: 40em) { a:hover { b: c } }\n",
        "</style><style type=text/less>@x: 1;</style><style>a { b: c }</style >x\n",
        "y</style><style/>\n",
        "<script>\n",
        "<!--\n",
        "  var x = 1 < 2 && \"a\" || 'b'; // a comment\n",
        "  function f(a) { return `t ${a}` / 2; }\n",
        "-->\n",
        "</script>\n",
        "<script type=\"module\" src=x.js></script><script type='text/html'><b>t</b></script>\n",
        "<script type=\"text/template\"><div>{{x}}</div></script><script>f()</SCRIPT >\n",
        "<script>r = /[a</SCRIPT>b]/; s = /x[^c</script>d]/g;</script>\n",
        "<b onclick=\"r = /[a\" c=\"]/\" onmouseover='x = /a[^b'>x</b>\n",
        "<script>a = 1; // x </script>y<script>s = \"a</script>b\"; t = `c</Script\t>d`</script>\n",
        "<script>/* c </script>*/ u = 1 </scripts> + 2;</script><style>a { content: \"x</style>\" }</style>\n",
        "</div></body></html>\n",
        // an escaped quote and a `//` comment end at the attribute's quote
        "<i style='content:\"\\'x\"' onmouseover='a // b'>i</i>\n",
    );
    readings("html", Lang::Html, text);
}

/// Dockerfile's readings (ADR-40): instructions, their flags and arguments, `ONBUILD`, JSON arrays,
/// continuations, comments and parser directives (here-documents on bash's scanner are pinned in
/// ada-parse's `dockerfile` tests, X-105).
#[test]
fn dockerfile() {
    let text = concat!(
        "# syntax=docker/dockerfile:1\n",
        "ARG BASE=alpine\n",
        "FROM rust:1.88-slim@sha256:abc AS build\n",
        "  # indented comment\n",
        "WORKDIR /src\n",
        "COPY --from=deps /cache /cache\n",
        "copy . .\n",
        "RUN apt-get update && \\\n",
        "    apt-get install -y \"curl\" 'jq' \\\n",
        "\n",
        "    && echo \"a \\\" b\"\n",
        "ENV PATH=\"/x:$PATH\" \\ \n",
        "ONBUILD RUN make\n",
        "MAINTAINER someone\n",
        "EXPOSE 8080\n",
        "RUN\n",
        "echo continues\n",
        "CMD [\"ada\", \"--help\"]\n",
        "ENTRYPOINT [\"ada\"]\n",
        "LABEL x=\"open\n",
        "lower case line\n",
        "HEALTHCHECK CMD true\n",
        "FROM scratch\n",
        "garbage here\n",
    );
    readings("dockerfile", Lang::Dockerfile, text);
}

/// Java properties' readings (ADR-40): comments, keys with escapes, the three separators, values
/// with escapes and continuations.
#[test]
fn properties() {
    let text = concat!(
        "# comment\n",
        "  ! another\n",
        "key = value\n",
        "key2:value2\n",
        "key3 value3\n",
        "a\\ b = c\\td \\u00e9 \\uZZ\n",
        "multi = one, \\\n",
        "  two, \\\n",
        "  three\n",
        "cont\\\n",
        "inued = x\n",
        "empty=\n",
        "   \n",
        "lone\n",
    );
    readings("properties", Lang::Properties, text);
}

/// CMakeCache's readings (X-104): comments, keys, types and values.
#[test]
fn cmake_cache() {
    let text = concat!(
        "# This is the CMakeCache file.\n",
        "//Path to a program.\n",
        "CMAKE_AR:FILEPATH=/usr/bin/ar\n",
        "K-2:STATIC=\n",
        "  K:BOOL=ON # x\n",
        "KEY\n",
        ":STRING=a\n",
        "K:T==x\n",
        "K:A B.c;v\n",
        "x // c\n",
    );
    readings("cmake_cache", Lang::CMakeCache, text);
}

/// fstab's readings (ADR-40): comments and the six fields.
#[test]
fn fstab() {
    let text = concat!(
        "# <file system> <dir> <type> <options> <dump> <pass>\n",
        "UUID=ab12\t/\text4\trw,relatime,x=1\t0 1\n",
        "/dev/sda2 none swap sw 0 0\n",
        "server:/export /nfs nfs4 _netdev 0 0 # c\n",
        "//srv/share /mnt cifs user=a 3 x y\n",
    );
    readings("fstab", Lang::Fstab, text);
}

/// pkg-config's readings (X-146, ada's own): variables, fields by their key, comments wherever a
/// `#` stands, escapes, a continued value, a template's placeholders.
#[test]
fn pkgconfig() {
    let text = concat!(
        "# zlib pkg-config file\n",
        "prefix=@CMAKE_INSTALL_PREFIX@\n",
        "exec_prefix = ${prefix}\n",
        "libdir=${exec_prefix}/lib # the libraries\n",
        "sharp=a\\#b$$c\n",
        "@pc_data@\n",
        "\n",
        "Name: zlib\n",
        "Description: zlib compression library, PKCS#11 cut here\n",
        "Version: @VERSION@\n",
        "URL: https://zlib.net/\n",
        "Requires: glib-2.0 >= 2.50, gio-2.0,libffi\n",
        "Requires.private: x<=1 y != 2\n",
        "Libs: -L${libdir} -lz@SUFFIX@ /usr/lib/libm.so\n",
        "Libs.Private: -pthread\n",
        "CFlags: -I${includedir} \\\n",
        "  -DZ=1 \\\n",
        "  -I/opt/x\n",
        "Unknown: some text\n",
        "not a key line\n",
    );
    readings("pkgconfig", Lang::PkgConfig, text);
}

/// Git Config's readings (X-177), as git reads a file: headers and subsections, a variable after
/// a header, a key alone, values with git's quotes, escapes, comments and continuations,
/// booleans and numbers alone, color words, and commands on bash's scanner (an alias's `!`,
/// `core.pager`, a filter's), one continued across lines; git's errors.
#[test]
fn gitconfig() {
    let text = concat!(
        "# user settings\n",
        "[user]\n",
        "\tname = Ada Lovelace\n",
        "\temail = ada@example.com ; a comment\n",
        "[core] editor = nvim\n",
        "\tpager = less -FRX\n",
        "\tautocrlf = false\n",
        "\tbigFileThreshold = 512m\n",
        "\tquotepath\n",
        "[alias]\n",
        "\tco = checkout\n",
        "\tup = !git fetch; git rebase\n",
        "\tlg = \"!git log --format=\\\"%h %s\\\" \\\n",
        "\t\t--graph\"\n",
        "[remote \"origin\"]\n",
        "\turl = https://example.com/x.git\n",
        "\tfetch = +refs/heads/*:refs/remotes/origin/*\n",
        "[color \"diff\"]\n",
        "\tmeta = 11\n",
        "\tnew = \"#00ff00\" bold no-ul\n",
        "[filter \"lfs\"]\n",
        "\tclean = git-lfs clean -- %f\n",
        "\trequired = true\n",
        "[section.Sub]\n",
        "\tkey = \"a \\\"q\\\"\\t\" b#c\n",
        "\tmulti = one \\\n",
        "\t\ttwo\n",
        "\tbad = \\q\n",
        "\t1bad = x\n",
    );
    readings("gitconfig", Lang::GitConfig, text);
}

/// x86's assembly's readings (X-171), a block a dialect, each read from the text: NASM's (labels
/// with and without `:`, data, `equ`, sections, its preprocessor's lines and a macro's body,
/// x86inc's registers, AVX-512's decorators, its strings and numbers; X-180's symbol types,
/// `REPX`'s and `AVX_INSTR`'s mnemonics), GAS's AT&T (directives, `%` registers, `$`
/// immediates, numeric labels and their `1b`, `;` separating statements, `#` comments, cpp's
/// lines and a `\`-continued `#define`, a `.macro`'s parameters), MASM's (X-180: data typed by
/// a size word).
#[test]
fn x86asm() {
    let nasm = concat!(
        "; hello, world\n",
        "%include \"x86inc.asm\"\n",
        "%define SYS_WRITE 1\n",
        "%define F(x) ((x) << 2)\n",
        "%macro SAD 2 ; w, h\n",
        "cglobal pixel_sad_%1x%2, 4, 5\n",
        "%%loop:\n",
        "    movdqa  m0, [r0+r1*2]\n",
        "    dec     r4d\n",
        "    movzx   t3d, byte [r0+t1]\n",
        "    jnz     %%loop\n",
        "%endmacro\n",
        "SAD 16, 16\n",
        "%ifdef WIN64 ; c\n",
        "%if ARCH_X86_64 == 1\n",
        "%assign i i+1\n",
        "%endif\n",
        "section .data\n",
        "msg     db  'hi', 10, \"x\\n\", `a\\n`, 0\n",
        "len     equ $ - msg\n",
        "struc pt\n",
        "    .x  resd 1\n",
        "endstruc\n",
        "section .text\n",
        "global _start\n",
        "global f:function hidden\n",
        "_start:\n",
        "    vpaddw  ymm1{k1}{z}, ymm2, [rax+rcx*8+0x10]\n",
        "    mov     dword [rsp+8], 0FFh\n",
        "    lea     rax, [rel msg]\n",
        "    rep movsb\n",
        "    mov     al, 1011b\n",
        "    call    printf wrt ..plt\n",
        "    REPX {psrad x, 4}, m0, m1\n",
        "AVX_INSTR addpd, sse2, 1, 0, 1\n",
        ".done:\n",
        "    jmp     short .done\n",
    );
    let gas = concat!(
        "/* AT&T */\n",
        "#include <sys/syscall.h>\n",
        "#define SAVE(r) \\\n",
        "\tpushq r; \\\n",
        "\tpushq %rbp\n",
        "\t.text\n",
        "\t.globl\tmain\n",
        "\t.type\tmain, @function\n",
        "main:\n",
        "\tmovq\t%rsp, %rbp\t# frame\n",
        "\tmovl\t$0, -4(%rbp)\n",
        "\tcmpb\t$'a, %al\n",
        "1:\tdecl\t%ecx; jnz 1b\n",
        "\tcall\tputs@PLT\n",
        "\t.section .rodata\n",
        ".LC0:\n",
        "\t.string \"hi\\n\"\n",
        "\t.macro\tsave reg, n=1\n",
        "\tpushq\t\\reg\n",
        "\t.endm\n",
    );
    let masm = concat!(
        "; MASM\n",
        ".code\n",
        "include ksamd64.inc\n",
        "f PROC FRAME\n",
        "    mov rax, QWORD PTR [rcx+8]\n",
        "    ret\n",
        "f ENDP\n",
        "x DD ?\n",
        "y DWORD ?\n",
        "msg BYTE \"hi\",0\n",
        "END\n",
    );
    readings_of("x86asm", Lang::X86Asm, &[nasm, gas, masm]);
}

/// ARM's assembly's readings (X-171), a block a dialect: AArch64's GAS (registers and their
/// arrangements, `#` immediates, `:lo12:`, system registers, conditions, numeric labels,
/// `.macro`'s `\` parameters, cpp's lines, `//` and `/* */`), ARM32's (`@` comments, register
/// lists, shifts, `=` literals, Thumb's directives), armasm's (labels in the first column,
/// `AREA`, `DCD`, `;` comments, X-180's `|…|` symbols) and Apple's arm64 (`;` comments, `@PAGE`).
#[test]
fn armasm() {
    let a64 = concat!(
        "// AArch64\n",
        "#include \"asmdefs.h\"\n",
        "#define N 4\n",
        "\t.text\n",
        "\t.global\tf\n",
        "\t.type\tf, %function\n",
        "f:\n",
        "\tstp\tx29, x30, [sp, #-16]!\n",
        "\tld1\t{v0.16b, v1.16b}, [x1], #32\n",
        "\tadrp\tx2, table\n",
        "\tadd\tx2, x2, :lo12:table\n",
        "\tmsr\tsctlr_el1, x0\n",
        "\tcsel\tw0, w1, wzr, eq\n",
        "1:\tsubs\tx3, x3, #1\n",
        "\tb.ne\t1b\n",
        "\t.macro\tpush2 a, b\n",
        "\tstp\t\\a, \\b, [sp, #-16]!\n",
        "\t.endm\n",
        "/* a\n",
        " b */\tret\n",
    );
    let a32 = concat!(
        "@ ARM32\n",
        "\t.syntax unified\n",
        "\t.thumb\n",
        "g:\tpush\t{r4-r7, lr}\t@ save\n",
        "\tldr\tr0, =0x12345678\n",
        "\taddeq\tr0, r0, r1, lsl #2\n",
        "\tvld1.8\t{d0-d3}, [r1]!\n",
        "\tbx\tlr\n",
    );
    let armasm = concat!(
        "; armasm\n",
        "        AREA    RESET, DATA, READONLY\n",
        "        AREA    |.text|, CODE, READONLY\n",
        "        IMPORT  |Image$$ER$$Base|\n",
        "        EXPORT  __Vectors\n",
        "__Vectors DCD   __initial_sp\n",
        "Reset_Handler   PROC\n",
        "loop    SUBS    R0, R0, #1\n",
        "        BNE     loop\n",
        "        ENDP\n",
        "        END\n",
    );
    let apple = concat!(
        "\t.global _main\n",
        "; Apple's arm64\n",
        "_main:\tadrp\tx0, msg@PAGE ; the page\n",
        "\tadd\tx0, x0, msg@PAGEOFF\n",
    );
    readings_of("armasm", Lang::ArmAsm, &[a64, a32, armasm, apple]);
}

/// RISC-V's assembly's readings (X-181): GAS's from the start (`;` a separator, numeric labels,
/// `#` comments, cpp's lines), ABI registers, `x5`, CSRs, `%hi`/`%pcrel_lo`, vector types, a
/// mask's `v0.t`, rounding modes, `.option`; RARS's `%` macro parameters.
#[test]
fn riscvasm() {
    let gas = concat!(
        "#include <asm/asm.h>\n",
        "# a comment\n",
        "\t.option\tnorelax\n",
        "\t.section .text.init, \"ax\", @progbits\n",
        "\t.globl\t_start\n",
        "_start:\taddi\tsp, sp, -16\t# a frame\n",
        "\tsd\tra, 8(sp); sd s0, 0(sp)\n",
        "1:\tauipc\ta0, %pcrel_hi(msg)\n",
        "\taddi\ta0, a0, %pcrel_lo(1b)\n",
        "\tcsrrw\tt0, mscratch, t0\n",
        "\tvsetvli\tt1, a2, e32, m2, ta, ma\n",
        "\tvle32.v\tv8, (a1), v0.t\n",
        "\tfcvt.w.d\ta0, fa1, rtz\n",
        "\tbeqz\tx5, 1b\n",
        "\tecall\n",
    );
    let rars = concat!(
        ".macro print_int (%x)\n",
        "\tli a7, 1\n",
        "\tadd a0, zero, %x\n",
        "\tecall\n",
        ".end_macro\n",
        ".data\n",
        "msg:\t.asciz \"hi\\n\"\n",
    );
    readings_of("riscvasm", Lang::RiscvAsm, &[gas, rars]);
}

/// MIPS's assembly's readings (X-181): GAS's (`.set noreorder`, `.ent`, linux's regdef.h names,
/// `%hi`/`%lo`, cpp's lines), MARS's (`$` registers, `$0`-`$31`, `.asciiz`, `syscall`, macros with
/// `%` parameters), armips' (`;` comments).
#[test]
fn mipsasm() {
    let gas = concat!(
        "#include <asm/regdef.h>\n",
        "\t.set\tnoreorder\n",
        "\t.ent\tf\n",
        "f:\tlui\tt0, %hi(table)\n",
        "\tlw\tv0, %lo(table)(t0)\n",
        "\tjr\tra\n",
        "\t addiu\tsp, sp, 8\t# the delay slot\n",
        "\t.end\tf\n",
    );
    let mars = concat!(
        ".data\n",
        "msg:\t.asciiz \"hello\"\n",
        ".text\n",
        "main:\tli $v0, 4\n",
        "\tla $a0, msg\n",
        "\tsyscall\n",
        "\tmtc1 $t1, $f2\n",
        "\tjr $31\n",
        ".macro push (%r)\n",
        "\tsw %r, ($sp)\n",
        ".end_macro\n",
    );
    let armips = concat!(
        "; armips\n",
        ".psx\n",
        ".create \"x.bin\", 0x80010000\n",
        "\tli t0, 0xA0<<24 ; a comment\n",
    );
    readings_of("mipsasm", Lang::MipsAsm, &[gas, mars, armips]);
}

/// Z80's assembly's readings (X-181): rgbds' (SM83's: `SECTION`, `::` labels, `.local` labels,
/// `[hl+]`, `ldh`, `\1`, graphics' numbers, `MACRO`), sjasmplus' and TASM's (labels without `:` in
/// the first column, `equ`, `defb`, `af'`, `(ix+5)`, `#` hex), z80asm's, sdas' `.area`; 8080's
/// (X-182: `m`, `psw`, CP/M's labels).
#[test]
fn z80asm() {
    let rgbds = concat!(
        "INCLUDE \"hardware.inc\"\n",
        "SECTION \"Main\", ROM0[$150]\n",
        "Main::\n",
        "\tldh a, [rLY]\n",
        "\tcp 144\n",
        "\tjr c, Main\n",
        ".loop\n",
        "\tld [hl+], a ; next\n",
        "\tdec b\n",
        "\tjr nz, .loop\n",
        "\tret z\n",
        "MACRO lb\n",
        "\tld \\1, (\\2 << 8) | \\3\n",
        "ENDM\n",
        "\tdw `01233210\n",
        "DEF COUNT EQU 4\n",
    );
    let sjasm = concat!(
        "\tDEVICE ZXSPECTRUM48\n",
        "\torg $8000\n",
        "start\tld hl, msg\n",
        "\tex af, af'\n",
        "\tld (ix+5), %10100101\n",
        "loop\tdjnz loop\n",
        "\tjp po, start\n",
        "msg\tdefb \"hi\", 0\n",
        "count\tequ 5\n",
        "\tld a, #FF\n",
    );
    let sdas = concat!(
        "\t.area _CODE\n",
        "\t.globl _main\n",
        "_main:\n",
        "\tld a, #0x10\n",
        "\tret\n",
    );
    let i8080 = concat!(
        "BDOS\tEQU\t5\n",
        "START:\tLXI\tH,BUF\t; the buffer\n",
        "\tMVI\tC,2\n",
        "\tMOV\tA,M\n",
        "\tPUSH\tPSW\n",
        "\tDAD\tD\n",
        "\tJNZ\tSTART\n",
        "\tCALL\tBDOS\n",
    );
    readings_of("z80asm", Lang::Z80Asm, &[rgbds, sjasm, sdas, i8080]);
}

/// 6502's assembly's readings (X-181): ca65's (`.segment`, `.proc`, `@` labels, `:` and `:+`,
/// `#<`, `:=`; X-182: `::` scopes), DASM's (`processor`, labels in the first column, `seg.u`,
/// `dc.b`, `'A`, `*=`), ACME's (`!byte`, `+`/`-` labels); X-182: Kick Assembler's (`!` labels, a
/// macro's call, `.for`, `{ }`, `//`), 64tass' (`.block`, `` #` ``); X-184: Merlin 32's.
#[test]
fn asm6502() {
    let ca65 = concat!(
        "\t.setcpu \"65C02\"\n",
        "\t.segment \"CODE\"\n",
        ".proc main\n",
        "\tlda #<msg\n",
        "\tldx #>msg\n",
        "@loop:\tsta $2000,x\n",
        "\tdey\n",
        "\tbne @loop\n",
        ":\tinx\n",
        "\tbne :-\n",
        "\trts\n",
        ".endproc\n",
        "_color := return0\n",
        "\t.tag MGTK::Rect\n",
        "\tjsr ::init\n",
        "\tleft := rect + MGTK::Rect::x1\n",
    );
    let dasm = concat!(
        "\tprocessor 6502\n",
        "\tseg.u Variables\n",
        "\torg $80\n",
        "Temp\tds 1\n",
        "\tseg Code\n",
        "\torg $f000\n",
        "Start\tsei\n",
        "\tcld\n",
        "\tldx #$FF\n",
        "\tlda #'A\n",
        "\tdc.b %10101010\n",
        "\t*= $1000\n",
        "\tjmp *\n",
    );
    let acme = concat!(
        "\t!to \"out.prg\", cbm\n",
        "-\tdex\n",
        "\tbne -\n",
        "\tbcc +\n",
        "\t!byte 1, 2, 3\n",
        "+\n",
    );
    let kick = concat!(
        ".label SCREEN = $0400\n",
        "BasicUpstart2(start)\n",
        "start:\n",
        "\tldx #0\n",
        "!loop:\tlda #$20 // a blank\n",
        "\tsta SCREEN,x\n",
        "\tinx\n",
        "\tbne !loop-\n",
        "\t!:\n",
        "\tbcc !-\n",
        ".for (var i = 0; i < 8; i++) {\n",
        "\t.byte i * 2\n",
        "}\n",
    );
    let tass = concat!(
        "*\t= $0801\n",
        "plot\t.proc\n",
        "\tlda #`table\n",
        "\tldx #<table\n",
        "\t.pend\n",
        "\t.block\n",
        "loop\tdex\n",
        "\tbne loop\n",
        "\t.bend\n",
    );
    // X-184: Merlin 32's (SourceGen's tests): `*` comment lines, `:` locals, `]` variables, `'…'`
    // strings, undotted data words
    let merlin = concat!(
        "* a comment\n",
        "]PTR     equ   $02\n",
        "         org   $1000\n",
        ":L1000   lda   #$01\n",
        "         sta   ]PTR\n",
        "         bne   :L1000\n",
        "         asc   'low ASCII str',00\n",
        "         asc   \"high\"\n",
        "         dfb   $80\n",
        "         lda   #'A'\n",
    );
    readings_of(
        "asm6502",
        Lang::Mos6502Asm,
        &[ca65, dasm, acme, kick, tass, merlin],
    );
}

/// 68k's assembly's readings (X-183): vasm's and Devpac's (labels in the first column, `.loop`,
/// `1$`, `section`, `xdef`, `dc.w`, `movem` lists, an index's size, `$FF`, `%0101`, `*` and `;`
/// comments, the comment field without a mark, `<…>` macro arguments, `\1`), asm68k's (`@` labels,
/// `rsset`, `rs.b`), AS' (`binclude`, `if`, `phase`), GAS's in Motorola's operands (EmuTOS's, SGDK's:
/// `.text`, `#include`, `|` comments) and MIT's (linux's `%sp@-`, `jbsr`), Easy68K's (`ORG`, `END`).
#[test]
fn m68kasm() {
    let vasm = concat!(
        "; startup\n",
        "\tsection\tcode,code_c\n",
        "\txdef\t_start\n",
        "_start\tmove.l\t4.w,a6\t\texec base\n",
        "\tlea\t$dff000,a5\n",
        "\tmove.w\t#$7fff,$9a(a5)\n",
        "\tmovem.l\td0-d7/a0-a6,-(sp)\n",
        ".loop\tmove.w\t(a0,d1.w*2),d2\n",
        "\tdbra\td0,.loop\n",
        "1$\tbtst\t#%0110,$bfe001\n",
        "\tbne.s\t1$\n",
        "\tmovem.l\t(sp)+,d0-d7/a0-a6\n",
        "\trts\t\t\tdone\n",
        "* tables\n",
        "\tcnop\t0,4\n",
        "table\tdc.w\t$0100,@17,'AB'\n",
        "\tds.b\t256\n",
        "PUSH\tmacro\n",
        "\tmove.\\0\t\\1,-(sp)\n",
        "\tendm\n",
        "\tEdT\t25,<No THEN in a test>\n",
        "\teven\n",
        "DONNÉES_AFFICH\tdc.w\t0\n",
        "\tlea\tDONNÉES_AFFICH,a6\tÉcran précédent\n",
    );
    let asm68k = concat!(
        "\trsset\t$FFFF0000\n",
        "v_buffer:\trs.b\t$200\n",
        "Sonic_Move:\n",
        "\tmoveq\t#0,d0\n",
        "@loop:\n",
        "\tmove.b\tobRoutine(a0),d0 ; get routine\n",
        "\tbeq.s\t@loop\n",
        "\tjmp\tSonic_Index(pc,d0.w)\n",
        "\tif Revision=0\n",
        "\tmove.w\t($FFFFF604).w,d1\n",
        "\tendc\n",
    );
    let as_ = concat!(
        "\tcpu 68000\n",
        "\tbinclude \"art/sonic.bin\"\n",
        "\tif (FixBugs) && (Revision >= 1)\n",
        "\tmove.w\t#make_art_tile(ArtTile_Sonic,0,0),art_tile(a0)\n",
        "\tendif\n",
        "\tdc.w\tobj_end-*\n",
    );
    let gas = concat!(
        "| startup.S\n",
        "#include \"asmdefs.h\"\n",
        "\t.globl\t_main\n",
        "\t.text\n",
        "_main:\n",
        "\tmove.l\t4(sp),a0\t\t| the basepage\n",
        "\tmove.w\t#0x2700,sr\n",
        "\tjsr\t_init\n",
        "\tmovea.l 4(%sp), %a0\t// the first parameter\n",
        "\tbeq.s\t1f\n",
        "1:\n",
        "\trts\n",
    );
    let mit = concat!(
        "ENTRY(__sys_fork)\n",
        "\tSAVE_SWITCH_STACK\n",
        "\tjbsr\tsys_fork\n",
        "\tlea\t%sp@(24),%sp\n",
        "\tmovel\t%a1,%sp@-\t| switch_stack pointer\n",
        "\tmoveml\t%sp@+,%d2-%d5\n",
        "\tmovel\t%a0@(%d1:l:4),%a0\n",
        "\trts\n",
    );
    let easy68k = concat!(
        "\tORG\t$1000\n",
        "START:\tMOVE.B\t#9,D0\n",
        "\tTRAP\t#15\n",
        "MSG\tDC.B\t'HELLO',0\n",
        "\tEND\tSTART\n",
    );
    readings_of(
        "m68kasm",
        Lang::M68kAsm,
        &[vasm, asm68k, as_, gas, mit, easy68k],
    );
}

/// `known_hosts`' readings (ADR-40): markers, host patterns, hashed hosts, key types and keys,
/// comments.
#[test]
fn known_hosts() {
    let text = concat!(
        "# c\n",
        "@revoked [a,b*]:22,1.2.3.4,::1 ssh-rsa AAAAB3NzaC1yc2E= a label\n",
        "|1|abcdefghijklmnopqrstuvwxyz0=|abcdefghijklmnopqrstuvwxyz0= ssh-dss x\n",
        "@cert-authority !*.example.com ecdsa-sha2-nistp256 AAAAE2VjZHNh\n",
    );
    readings("known_hosts", Lang::KnownHosts, text);
}

/// SSH Config's readings (X-060): keywords, `Host` and `Match` blocks, values by kind, a command's
/// value on bash's scanner (a command's name in bash's color for it, X-093).
#[test]
fn ssh_config() {
    let text = concat!(
        "# a comment\n",
        "Host github.com *.example.org !bad ?x\n",
        "  HostName 192.168.1.10\n",
        "  User git\n",
        "  Port 2222\n",
        "  IdentityFile ~/.ssh/id_ed25519\n",
        "  ForwardAgent yes\n",
        "  StrictHostKeyChecking ask\n",
        "  Ciphers +aes128-ctr,chacha20-poly1305@openssh.com,3des-cbc\n",
        "  HostKeyAlgorithms -ssh-dss,ssh-ed25519\n",
        "  ServerAliveInterval \"60s\"\n",
        "  LocalForward 8080 localhost:80\n",
        "  ProxyCommand ssh -W %h:%p bastion\n",
        "  ControlPath ~/.ssh/cm-%r@%h:%p\n",
        "  SendEnv LANG LC_*\n",
        "Match host *.corp user admin exec \"test -f /tmp/x\"\n",
        "  ForwardX11 no\n",
        "Match originalhost x canonical all\n",
        "  LocalCommand echo %n\n",
        "Match localnetwork 10.0.0.0/8,!fe80::/10 tagged work command sftp final\n",
        "  KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512@openssh.com\n",
    );
    readings("ssh_config", Lang::SshConfig, text);
}

/// SSHD Config's readings (X-060): keywords, `Match` blocks, values by kind, `ForceCommand`'s value
/// on bash's scanner.
#[test]
fn sshd_config() {
    let text = concat!(
        "# $OpenBSD$\n",
        "Port 22\n",
        "ListenAddress 0.0.0.0\n",
        "PermitRootLogin no\n",
        "KexAlgorithms curve25519-sha256,diffie-hellman-group14-sha1\n",
        "MACs hmac-sha2-256,hmac-md5\n",
        "AuthorizedKeysFile .ssh/authorized_keys %h/.ssh/keys\n",
        "RekeyLimit 1G 1h\n",
        "Banner none\n",
        "Subsystem sftp /usr/lib/ssh/sftp-server\n",
        "Match User anoncvs,!root Address 10.0.0.0/8 LocalPort 2222\n",
        "  X11Forwarding no\n",
        "  ForceCommand cvs server\n",
        "Match all\n",
        "Match invalid-user\n",
        "Match rdomain a version OpenSSH_10.* user superuser\n",
    );
    readings("sshd_config", Lang::SshdConfig, text);
}

/// Crontab's readings (X-059): variables, schedules, `@` nicknames, a command on bash's scanner to
/// its line's end.
#[test]
fn crontab() {
    let text = concat!(
        "# m h dom mon dow command TODO: x\n",
        "SHELL=/bin/bash\n",
        "MAILTO=  # nobody\n",
        "CRON_TZ=UTC\n",
        "*/5 * * * * /usr/bin/php /var/www/cron.php > /dev/null 2>&1\n",
        "15,45 1-5 1-31/2 Jan-Mar mon-fri echo $HOME; ls # done\n",
        "0 0 15W * 5L cmd\n",
        "0 0 ? x5 MON#2 cmd\n",
        "60 24 0 13 8 cmd\n",
        "5, ,5 ** */ Sunday cmd\n",
        "00 1-2-3 H H(0-5) * cmd\n",
        "  0 0 * * *\tcd /srv && ./run.sh \"$(date +%F)\"\n",
        "@reboot sleep 60 && /opt/start.sh\n",
        "@daily#c\n",
        "@weekly\n",
        "@foo bar # c\n",
        "garbage line # c\n",
        "  abc def\n",
        "cron x\n",
        "PATH = /bin:/usr/bin\n",
        "05 04 * * sun~2 root test -x /x && /x\n",
    );
    readings("crontab", Lang::Crontab, text);
}

/// nginx's readings (X-061): directives, blocks, variables, strings, regexes in `location` and
/// `if`, numbers with units, comments.
#[test]
fn nginx() {
    let text = concat!(
        "\u{feff}user  www-data;  # who\n",
        "worker_processes  auto;\n",
        "events {\n",
        "    worker_connections  1024;\n",
        "}\n",
        "http {\n",
        "    include       mime.types;\n",
        "    log_format  main  '$remote_addr - $remote_user [$time_local] \"$request\" '\n",
        "                      '$status $body_bytes_sent';\n",
        "    sendfile on; keepalive_timeout 65s;\n",
        "    map $http_upgrade $connection_upgrade {\n",
        "        default upgrade;\n",
        "        ''      close;  # none\n",
        "    }\n",
        "    upstream backend {\n",
        "        server 10.0.0.1:8080 weight=5;\n",
        "        ip_hash;\n",
        "    }\n",
        "    server {\n",
        "        listen 80 default_server;\n",
        "        listen [::]:443 ssl http2;\n",
        "        server_name example.com *.example.com;\n",
        "        allow 192.168.1.0/24; deny all;\n",
        "        location ~* \\.(jpg|png|gif)$ { expires 30d; }\n",
        "        location = /50x.html { root html; }\n",
        "        location ^~ /static/ { alias /var/www/static/; }\n",
        "        location /api {\n",
        "            proxy_set_header Host $host;\n",
        "            proxy_pass http://backend;\n",
        "            add_header Cache-Control \"public, max-age=300\" always;\n",
        "        }\n",
        "        if ($http_user_agent ~ MSIE) {\n",
        "            rewrite ^(.*)$ /msie/$1 break;\n",
        "        }\n",
        "        if ($request_uri !~* \"^/ok\") { return 403; }\n",
        "        rewrite \\.php$ /index.php last;\n",
        "        set $a \"x\\\"y $b\";\n",
        "        client_max_body_size 10m;\n",
        "        stub_status;\n",
        "        limit_req zone=one burst=5;\n",
        "        brotli on;\n",
        "        error_page 500 502 503 504 /50x.html;\n",
        "    }\n",
        "    types {\n",
        "        text/html  html htm;\n",
        "        application/vnd.ms-excel xls;\n",
        "    }\n",
        "    server_name ~^(www\\.)?a\\.com$ # it's\n",
        "        b.com; # c\n",
        "    if ($uri ~* (a|b)\\.php$) { return 403; }\n",
        "    set $b \"c:\\\\\"; root /it's;\n",
        "    ip_hash;\n",
        "}\n",
    );
    readings("nginx", Lang::Nginx, text);
}

/// PHP's readings (X-099, a scanner of ada's own): a file that opens with `<?php` and a template's
/// HTML, namespaces and uses, a doc comment, classes, functions and their parameters,
/// interpolation, heredocs and nowdocs, SQL in a string, casts, closures, `?>` and islands in HTML.
/// Departures from bat's grammar (attributes, HTML one stream across PHP's islands, an indented
/// heredoc closer) are pinned in ada-parse's `php` tests.
#[test]
fn php() {
    let text = concat!(
        "<?php\n",
        "namespace App\\Http;\n",
        "\n",
        "use Foo\\Bar as Baz, Qux;\n",
        "use function strlen;\n",
        "use const PHP_EOL;\n",
        "\n",
        "/**\n",
        " * A doc, {@inheritdoc}.\n",
        " * @param int $x the x\n",
        " * @return string\n",
        " */\n",
        "abstract class Foo extends Bar implements \\Countable, Baz\n",
        "{\n",
        "    use SomeTrait;\n",
        "    const ANSWER = 42;\n",
        "    public static ?int $count = 0;\n",
        "    protected array $items = [];\n",
        "\n",
        "    public function __construct(private Foo $foo, int $n = 3, ...$rest)\n",
        "    {\n",
        "        parent::__construct();\n",
        "        $this->name = strtolower($foo->name . 'x');\n",
        "        $y = self::ANSWER + static::$count++ ?? Foo::class;\n",
        "        if ($y instanceof \\DateTime && !empty($rest)) {\n",
        "            return array_map(fn($a) => $a * 2, $rest);\n",
        "        }\n",
        "        echo \"Hello $name, {$this->name}, $a->b, $c[0] and ${x} \\n\";\n",
        "        $q = MY_CONST . E_ALL . PHP_EOL . true . null;\n",
        "        $r = Foo\\Bar\\baz(1, 2.5, 0x1F, 0b101, 1_000);\n",
        "        $s = $obj?->prop['key'][0] <=> $t;\n",
        "        foreach ($list as $k => &$v) { continue; }\n",
        "        try { throw new \\RuntimeException(\"bad\"); } catch (\\Exception $e) { }\n",
        "        $sql = 'SELECT * FROM t WHERE id = 1';\n",
        "        $h = <<<EOT\n",
        "          Hello $name!\n",
        "          EOT;\n",
        "        $h = <<<\"EOT\"\n",
        "          it's $name\n",
        "          EOT;\n",
        "        $m = match (true) { $x, $y => static fn (?int $a): string => $a?->b, default => 0o17 };\n",
        "        $p = function ((A&B)|null $a, C $c) { yield from $a |> trim(...); };\n",
        "        $n = <<<'EOT'\n",
        "        raw $x\n",
        "        EOT;\n",
        "        // a comment\n",
        "        # another\n",
        "        /* block */\n",
        "        $b = (int) $x + (string)$y;\n",
        "        $f = function ($x) use (&$y): int { return 1; };\n",
        "    }\n",
        "}\n",
        "interface I extends J {}\n",
        "trait T {}\n",
        "label:\n",
        "goto label;\n",
        "enum Suit: string implements L {\n",
        "    final public const ?Suit WILD = self::Spades;\n",
        "    case Spades = 'S';\n",
        "}\n",
        "trait U { use T; private readonly Foo $a, $b; }\n",
        "?>\n",
        "<div class=\"a\"><?= $x ?></div>\n",
        "<?php if ($y): ?>\n",
        "  <p>yes</p>\n",
        "<?php endif; ?>\n",
    );
    readings("php", Lang::Php, text);
}

/// Ruby's readings (X-100, a scanner of ada's own): classes, modules, methods, blocks, symbols,
/// strings with interpolation, percent literals, here-documents (a SQL body), numbers,
/// `begin`/`rescue`, `case`, `__END__`, regex literals in Ruby's dialect (X-114), and `/`, `<<`
/// and `?` by Ruby's lexer state, a name assigned before a local variable (X-118). Ruby's
/// here-document readings are pinned in ada-parse's `ruby` tests.
#[test]
fn ruby() {
    let text = concat!(
        "#!/usr/bin/env ruby\n",
        "# frozen_string_literal: true\n",
        "require \"json\"\n",
        "require_relative 'lib/thing'\n",
        "\n",
        "module Shop::Billing\n",
        "  class Invoice < ApplicationRecord::Base\n",
        "    include Comparable\n",
        "    attr_accessor :total, :lines\n",
        "    TAX_RATE = 0.25\n",
        "    DEFAULTS, LIMITS = {}, []\n",
        "\n",
        "    def initialize(lines = [], total: 0, **opts, &blk)\n",
        "      @lines = lines\n",
        "      @@count ||= 0\n",
        "      $stdout.sync = true\n",
        "    end\n",
        "\n",
        "    def self.parse(text) = new(JSON.parse(text))\n",
        "    def empty? = lines.none?(\"X::Y\") # it's\n",
        "    def self.keys = %w[\\[ \\] a]\n",
        "    def ^(other) = %i[<=> ^].map { [:<=>, :^] }\n",
        "\n",
        "    def <=>(other)\n",
        "      total <=> other.total\n",
        "    end\n",
        "\n",
        "    def to_s\n",
        "      \"Invoice #{id}: #{format('%.2f', total)} (#@lines)\\n\"\n",
        "    end\n",
        "\n",
        "    def each_line\n",
        "      lines.each do |line, i = 0|\n",
        "        next if line.nil?\n",
        "        yield line unless line.empty?\n",
        "      end\n",
        "      lines.map { |l| l.amount * 2 }.sum\n",
        "    end\n",
        "\n",
        "    def matches?(pattern)\n",
        "      name =~ /inv-/i ? $1.to_i : %r{a/b}x.match?(name)\n",
        "    end\n",
        "\n",
        "    private\n",
        "\n",
        "    def sql\n",
        "      <<~SQL\n",
        "        SELECT id, total FROM invoices\n",
        "        WHERE id = #{id} -- one\n",
        "      SQL\n",
        "    end\n",
        "\n",
        "    def note\n",
        "      <<-EOS.strip\n",
        "        A note: #{@lines.size} lines \\t done\n",
        "      EOS\n",
        "    end\n",
        "  end\n",
        "end\n",
        "\n",
        "x = [1, 0x1F, 0b101, 017, 1_000, 1.5, 1e-3, 2r, 3i]\n",
        "y = %w[a b c] + %i(d e) + %q{f {g}} + [%Q<h #{x}>]\n",
        "z = a ? b : c\n",
        "w = :sym, :\"quoted #{x}\", ?a\n",
        "begin\n",
        "  raise ArgumentError, \"bad\" if x.empty? && !y\n",
        "rescue => e\n",
        "  warn e.message\n",
        "ensure\n",
        "  puts \"done\"\n",
        "end\n",
        "case x\n",
        "when Integer then 1\n",
        "else 2\n",
        "end\n",
        "buf=[]; n = 4\n",
        "buf <<x if x!=1\n",
        "puts <<~TXT, n /2, buf.size / 2\n",
        "  #{buf}\n",
        "TXT\n",
        "expect(out).to match /done$/\n",
        "PATTERN = /\n",
        "  \\A\\d+\n",
        "/x\n",
        "t = c ?abc : ?d\n",
        "f(?\\C-a, 1<<2, module?(x))\n",
        "__END__\n",
        "data\n",
    );
    readings("ruby", Lang::Ruby, text);
}

/// Swift's readings (X-101, a scanner of ada's own): declarations, attributes, functions and their
/// parameters, generics, closures, strings with interpolation, operators, comments.
#[test]
fn swift() {
    let text = concat!(
        "#!/usr/bin/env swift\n",
        "import Foundation\n",
        "@testable import Kit\n",
        "import struct Foundation.Date\n",
        "/// A thing.\n",
        "/** Docs. */\n",
        "@objc public final class Foo: NSObject, Bar {\n",
        "    private(set) var x: Int = 5\n",
        "    weak var delegate: Delegate?\n",
        "    lazy var names: [String: Any] = [:]\n",
        "    let s = \"a\\(b.c + 1)d\\n\\t\\\"\"\n",
        "    @available(iOS 13, *) func run<T: Equatable>(_ a: T, b: Array<Int>) throws -> Bool {\n",
        "        return a == a && !c || x != 1\n",
        "    }\n",
        "    static func + (lhs: Foo, rhs: Foo) -> Foo { lhs }\n",
        "    func compute() -> Dictionary<String, Int> { [:] }\n",
        "}\n",
        "let y = x-1 + -2 * 0x1F + 0b101 + 0o17 + 1e5 + 1_000 % 3\n",
        "z?.bar(a ?? b)!.baz\n",
        "guard let q = try? f() else { fatalError(\"no\") }\n",
        "arr.map { $0 + 1 }.filter { $0 > 2 }\n",
        "switch v { case .a: break; default: () }\n",
        "let t = x ? 1 : 2\n",
        "for i in 0..<10 where i > 2 { continue }\n",
        "while true { repeat { } while false }\n",
        "do { try g() } catch { throw e }\n",
        "if let v = w as? Int, w is String { defer { } }\n",
        "let n: Int8 = nil, u: UInt64 = 0, c: Character = \"c\"\n",
        "x += 1; x -= 1; x &+= 1; y = x << 2 >> 1 & 3 | 4 ^ 5\n",
        "let r = a ... b, h = a..<b\n",
        "var v: Int { get { 1 } set { } }\n",
        "extension Foo: P where T: Q { }\n",
        "enum E: String { case a = \"x\", b }\n",
        "typealias F = (Int) -> Void\n",
        "subscript(i: Int) -> Int { 0 }\n",
        "init?(raw: String) { self.init() ; super.foo() }\n",
        "#if DEBUG\n",
        "let d = __FILE__ + __LINE__\n",
        "#endif\n",
        "/* block */ let w = 2 // trailing\n",
        "public actor A { nonisolated(unsafe) var a = 3.14; associatedtype B }\n",
        "func f(_ x: some View, y: borrowing T) async throws -> any P where T: Q {\n",
        "    async let z = try await g(0x1p-2, t.0.1, 1...5, -2.5e-3)\n",
        "    queue.async { any in any.x }\n",
        "}\n",
        "public macro m<T>(_ v: T) = #externalMacro(module: \"M\", type: \"S\")\n",
        "indirect enum F { case a }\n",
        "#elseif os(iOS)\n",
        "if #available(iOS 13.0, *) { h(#selector(i), #line) }\n",
    );
    readings("swift", Lang::Swift, text);
}

/// CMake's readings (X-104, a scanner of ada's own): commands, arguments quoted and unquoted,
/// variables and generator expressions, bracket arguments and comments, builtins' keywords, a
/// `MATCHES [[…]]` regex as CMake reads it (X-106).
#[test]
fn cmake() {
    let text = concat!(
        "cmake_minimum_required(VERSION 3.16)\n",
        "project(foo LANGUAGES CXX)\n",
        "#[==[ a bracket\n",
        "comment ]==] after\n",
        "set(FOO bar CACHE STRING \"doc\" FORCE)\n",
        "set(X 1 CACHE PATHS \"d\")\n",
        "set(${X}_y 1 PARENT_SCOPE)\n",
        "SET(\n",
        "  Y 2)\n",
        "if(NOT DEFINED FOO AND (A OR B) OR C VERSION_LESS_EQUAL 2)\n",
        "  message(STATUS \"x ${FOO} $ENV{HOME} $<CONFIG:Debug> \\n \\q ; a\\\n",
        "b\")\n",
        // a regex on a later line than its `MATCHES` departs from bat (X-108): ada-parse's tests
        "elseif(X MATCHES [[^a(b|[0-9]+.*)\\.c$]] OR Y\n",
        "  [=[raw]=])\n",
        "  break()\n",
        "else()\n",
        "endif()\n",
        "endif()\n",
        "else junk\n",
        "function(my_fn a b)\n",
        "  continue()\n",
        "  break()\n",
        "endfunction()\n",
        "macro(m)\n",
        "endmacro()\n",
        "foreach(x IN LISTS y ITEMS z)\n",
        "  if(x)\n",
        "    continue()\n",
        "  endif()\n",
        "endforeach()\n",
        "while(A)\n",
        "endwhile()\n",
        "my_cmd(FOO BAR_1 foo FOO=1 FOO-x (a b) \"s\" [[raw]] PROPERTIES FOO/${X}#c\n",
        "BAR)\n",
        "foo(a\\;b\\q c 'x y' -D${A}=\"$<$<CXX_COMPILER_ID:GNU>:-Wall ${W}>\")\n",
        "target_link_libraries(foo PRIVATE bar (x) y)\n",
        "add_executable(foo WIN32 src/a.c)\n",
        "add_custom_command(OUTPUT x USES_TERMINAL COMMAND_EXPAND_LISTS)\n",
        "install(TARGETS x INCLUDES DESTINATION y RUNTIME DESTINATION bin) # trailing\n",
        "include(foo OPTIONAL RESULT_VARIABLE res)\n",
        "if # c\n",
        "(x)\n",
        "endif()\n",
        "message (STATUS x) junk\n",
        "target_compile_options(x PRIVATE $<$<A:b>:c # d\n",
        ">)\n",
        "Set_Property(X ${a_${b}} ${A # e\n",
        "})\n",
        // X-236: an argument's end, its escapes and comments before what a `${` or `$<` leaves open
        "set(a \"$<A:${b}\" \"$<A:\\\"b#c\\\">\" $<A:(b)> $<A:${c})\n",
        // X-119: a command as CMake parses one, `@ONLY` and `debug` keywords, a template's
        // placeholder; X-110: a generic command's bracket argument
        "configure_file(a.in a @ONLY)\n",
        "target_link_libraries(t debug a optimized b)\n",
        "add_custom_target(t COMMAND $(MAKE) -C (x))\n",
        "@PACKAGE_INIT@\n",
        "check_c_source_compiles([[int main(void) { return \"\"; }]] HAVE_X)\n",
        "endif() endif()\n",
    );
    readings("cmake", Lang::CMake, text);
}

/// CMake's header templates (X-140): C's and C++'s scanner, `#cmakedefine` a `#define`, `@VAR@`
/// and `${VAR}` placeholders in code, strings, comments and directives.
#[test]
fn cmake_headers() {
    let text = concat!(
        "/* config.h.in: @PROJECT_NAME@'s, see ${DOC_URL} or me@example.com */\n",
        "#ifndef CONFIG_H\n",
        "#define CONFIG_H\n",
        "#cmakedefine HAVE_UNISTD_H 1\n",
        "#cmakedefine01 ENABLE_X\n",
        "# cmakedefine HAVE_${NAME} @VALUE@\n",
        "#define VERSION \"@PROJECT_VERSION@\"\n",
        "#define PREFIX \"${CMAKE_INSTALL_PREFIX}\"\n",
        "#include \"@GEN_DIR@/gen.h\"\n",
        "static const int k = @K@ + ${J};\n",
        "int z_@SUFFIX@(void);\n",
        "#endif\n",
    );
    readings("cmake_headers", Lang::CMakeCHeader, text);
    readings("cmake_headers_cpp", Lang::CMakeCppHeader, text);
}

/// Terraform's readings (X-102, a scanner of ada's own): blocks and their labels, attributes, objects' keys
/// (`=`, `:`, a traversal), for-expressions, calls and builtins, templates with their directives and strip
/// markers, HCL's escapes, a string ended with its line, here-documents, comments.
#[test]
fn terraform() {
    let text = concat!(
        "# Terraform: blocks, attributes, objects\n",
        "terraform {\n",
        "  required_providers {\n",
        "    aws = { source = \"hashicorp/aws\", version = \"~> 5.0\" }\n",
        "    null = { source = \"hashicorp/null\" }\n",
        "  }\n",
        "}\n",
        "resource \"aws_instance\" \"web\" {\n",
        "  ami           = \"ami-${var.ami_id}\"\n",
        "  count         = var.enabled ? 1 : 0\n",
        "  nullable=false\n",
        "  tags = merge(local.tags, {\n",
        "    Name      = \"web-${count.index}\"\n",
        "    \"k-1\"     = 2\n",
        "    eventName : [\"INSERT\"]\n",
        "  })\n",
        "  dynamic \"ingress\" {\n",
        "    for_each = var.rules\n",
        "    content {\n",
        "      from_port = ingress.value.port\n",
        "    }\n",
        "  }\n",
        "  lifecycle { ignore_changes = [tags] }\n",
        "}\n",
        "module \"vpc.a/b\" {\n",
        "  source    = \"./modules/vpc\"\n",
        "  providers = { aws.west = aws.west }\n",
        "}\n",
        "moved {\n",
        "  from = aws_instance.old\n",
        "  to   = aws_instance.web\n",
        "}\n",
        "path \"secret/data/*\" { capabilities = [\"read\"] }\n",
        "block_type bare-label \"q\" {}\n",
        "locals {\n",
        "  ids   = [for s in var.subnets : s.id if s.public]\n",
        "  by_az = { for k, v in local.m : k => v... }\n",
        "  first = try(aws_instance.web[*].id, a.0, (b), my_fn(c), -1.5e3, d.*.e)\n",
        "  _hidden = can(regex(\"^a\", var.x)) && !false || null == true\n",
        "  t     = list(string)\n",
        "  esc   = \"a\\\"b\\n \\\\ \\u00e9 \\U0001F600 $${no} %%{no} \\.\"\n",
        "  tpl   = \"%{ if var.x ~}yes%{ else }no%{ endif ~} ${ {a = 1}.a }\"\n",
        "  open  = \"runs to the line's end\n",
        "  multi = \"${\n",
        "    var.x\n",
        "  } after\"\n",
        "  doc   = <<-EOT\n",
        "    hello ${var.name} $${literal}\n",
        "    %{ for x in var.l ~}${x}%{ endfor }\n",
        "    EOT\n",
        "  json = jsonencode(<<EOF\n",
        "{\"a\": 1}\n",
        "EOF\n",
        "  )\n",
        "}\n",
        "// a line comment\n",
        "x = 1 /* inline */ + 2\n",
        "/* a block\n",
        "   comment */ y = 3\n",
    );
    readings("terraform", Lang::Terraform, text);
}

/// Nix's readings (X-103, a scanner of ada's own): a function's formals (on one line and across lines, `...`, `@`),
/// `let` and `in`, bindings' attribute paths (a name's, a string's and an interpolation's parts), `inherit` and its
/// source, `with` and `assert`, lambdas, members (a builtin under `builtins` only), the global builtins, strings of
/// both kinds with their escapes and interpolations, `$${` as text, paths (relative, absolute, home, search paths,
/// through an interpolation), URIs, floats, operators, comments and their remarks. Shell in a phase's `''…''` strings
/// (X-147: interpolations Nix's, Nix's escapes, a here-document's closer under the string's indentation, a string
/// spliced from `lib.optionalString`, strings joined by `+` one script, a writer's script but not a string in its
/// arguments' set) and regexes in `builtins.match` and `lib.split` (X-148: POSIX's ERE, `\\` the regex's `\`).
#[test]
fn nix() {
    let text = concat!(
        "# Nix: a package, its formals and bindings\n",
        "{ lib, stdenv, fetchurl ? null, ... }@args:\n",
        "{ pkgs\n",
        ", enableFoo ? false\n",
        ", ...\n",
        "}:\n",
        "let\n",
        "  cfg = config.services.foo;\n",
        "  inherit (pkgs) hello;\n",
        "  inherit lib map;\n",
        "  f = { x, y ? { }, ... }: x * y;\n",
        "  g = x: y: x + y;\n",
        "in\n",
        "assert enableFoo -> stdenv.isLinux;\n",
        "rec {\n",
        "  pname = \"foo\";\n",
        "  version = \"1.0\";\n",
        "  src = fetchurl { url = \"https://x.org/${pname}-${version}.tar.gz\"; hash = \"sha256-abc\"; };\n",
        "  meta = with lib; { license = licenses.mit; platforms = platforms.linux; };\n",
        "  \"quoted.key\".a = 1;\n",
        "  ${dyn}.b = 2;\n",
        "  a.\"b\".${c}.d = 3;\n",
        "  passthru.tests = { inherit (pkgs) hello; };\n",
        "  buildInputs = [ pkgs.openssl ] ++ lib.optional stdenv.isLinux pkgs.systemd;\n",
        "  x = if a > 1 then \"yes\" else \"no\";\n",
        "  y = a.b or \"default\";\n",
        "  z = !true && false || null == (attrs ? key) // { };\n",
        "  n = [ 42 1.5 1.5e3 .5 (-1) ];\n",
        "  w = builtins.readFile ./x.txt + toString (import ./y.nix { }) + lib.map f [ ];\n",
        "  p = [ ./foo.nix ../bar/baz /etc/nixos ~/x <nixpkgs> <nixpkgs/lib> a/b ./foo/${name}.nix ];\n",
        "  u = [ https://example.org/a?b=c git+https://x.org/y ];\n",
        "  e = \"a \\n \\\" \\${no} $${no} $$${yes} \\\\\";\n",
        "  s = ''\n",
        "    text ${x} ''${no} ''' ''\\n $${no}\n",
        "    ${ \"in ${y}\" } ${placeholder \"out\"}/bin\n",
        "  '';\n",
        "  m = \"multi\n",
        "    line\";\n",
        "  postPatch = ''\n",
        "    substituteInPlace Makefile --replace-fail gcc \"${stdenv.cc}/bin/cc\"\n",
        "    for f in $out/bin/*; do wrapProgram \"$f\" --prefix PATH : ${lib.makeBinPath [ jq ]}; done\n",
        "    cat > $out/etc/x.conf <<EOF\n",
        "    home=''${HOME} # ${x}\n",
        "    EOF\n",
        "    ${lib.optionalString stdenv.isDarwin ''\n",
        "      install_name_tool -id $out/lib/libx.dylib $out/lib/libx.dylib\n",
        "    ''}\n",
        "  '' + ''\n",
        "    rm -r $out/share/doc\n",
        "  '';\n",
        "  t = runCommand \"t\" { f = writeText \"f\" ''not shell''; } ''ln -s ${f} $out'';\n",
        "  r = builtins.match \"([a-z]+)-([0-9.]+)\\\\.tar\\\\.gz$\" name;\n",
        "  q = lib.split \"[[:space:]]+${sep}(,|;)\" str;\n",
        "}\n",
        "# TODO: remarks as words, not in DEBUG\n",
        "/* FIXME a block\n",
        "   comment BUG !!! */\n",
    );
    readings("nix", Lang::Nix, text);
}

/// `.env`'s readings (ADR-40): comments, `export`, keys, values quoted and bare, interpolation,
/// escapes, numbers and constants.
#[test]
fn dotenv() {
    let text = concat!(
        "# comment\n",
        "export DATABASE_URL=\"postgres://${USER}:$PASS@host/db\\n\" # c\n",
        "DEBUG = true\n",
        "N=0x1F\n",
        "F=1.5e+3\n",
        "G=.5\n",
        "H=1. 2.x\n",
        "S='single $NOT'\n",
        "M=\"multi\n",
        "line {x} $$y\"\n",
        "EXPORTER=null\n",
        "a=b=c\n",
    );
    readings("dotenv", Lang::DotEnv, text);
}

/// Git's files' readings (ADR-40): ignore patterns, attributes, mailmap entries, a link file's
/// `gitdir:`.
#[test]
fn git() {
    let ignore = concat!(
        "# build output\n",
        "/target/\n",
        "!keep.me\n",
        "*.log ; not a comment\n",
        "**/node_modules\n",
        "docs/[!a-c]*.md\n",
        "a[]b]c\n",
        "a[x\n",
        "\\#literal \\ \n",
        "$HOME/../.cache/./x\n",
        "C:/drive ~/home\n",
        "   \n",
        ";a.txt\n",
        "  # a pattern\n",
    );
    readings("git_ignore", Lang::GitIgnore, ignore);
    let attributes = concat!(
        "# attributes\n",
        "* text=auto eol=lf\n",
        "*.png binary -diff\n",
        "*.rs diff=rust merge=union filter=lfs encoding=UTF-16 whitespace=tab-in-indent,trailing-space\n",
        "\"quoted path\" -text !eol custom=a,b, x=\"q\\\"v\"\n",
        "[attr]binary -diff -merge -text\n",
        "-bad op\n",
        "path/[ab]*.c foo= bar\n",
        "  # a comment\n",
        ";a.txt text\n",
    );
    readings("git_attributes", Lang::GitAttributes, attributes);
    let mailmap = concat!(
        "# mailmap\n",
        "Proper Name <proper@email.xx>\n",
        "<proper@email.xx> <commit@email.xx>\n",
        "Proper Name <proper@email.xx> Commit Name <commit@email.xx>\n",
        "Name Only\n",
        "<bad email> x\n",
        "; a name <x@email.xx>\n",
    );
    readings("git_mailmap", Lang::GitMailmap, mailmap);
    let link = concat!(
        "gitdir: ../.git/modules/sub\n",
        "  gitdir :C:\\repo\\.git.\n",
        "gitdir: ~/x/*\n",
        "notgitdir: x\n",
        "# comment\n",
        "gitdir\n",
    );
    readings("git_link", Lang::GitLink, link);
}

/// Makefile's readings (X-097, a scanner of ada's own): rules, targets and prerequisites, variables
/// and their assignments, functions, conditionals, `define`, directives; recipes on bash's scanner
/// (X-094), a make token a word in the shell's text and `$$` its `$`, as make hands the shell its
/// line.
#[test]
fn make() {
    let text = concat!(
        "# build \\\n",
        "  continued comment\n",
        "include config.mk\n",
        "-include $(wildcard *.d)\n",
        "vpath %.c src\n",
        "CC ?= gcc\n",
        "CFLAGS := -O2 -Wall # flags\n",
        "OBJS = $(patsubst %.c,%.o,$(SRCS)) ${EXTRA:.c=.o}\n",
        "override LDFLAGS += -lm\n",
        "export PATH := $(HOME)/bin:$(PATH)\n",
        "REV != git rev-parse --short HEAD\n",
        "RUN = sh -c 'echo \"$$1\" && exit 0'\n",
        "define HELP =\n",
        "  usage: make [target]\n",
        "endef\n",
        "ifeq ($(CC),gcc)\n",
        "  WARN = -Wextra\n",
        "else ifneq \"$(CC)\" 'clang'\n",
        "endif\n",
        "all: $(OBJS) | dirs ; @echo inline\n",
        "%.o: %.c config.h\n",
        "\t@gcc $(CFLAGS) -c $< -o $@\n",
        "\t-rm -f \"$@.tmp\" 2>/dev/null || true\n",
        "\tfor f in $^; do [ -e \"$<\" ] && echo `basename $@`; done\n",
        "\tf() { printf '%s' $<; }; f x\n",
        "test: CFLAGS += -g\n",
        "test:: all\n",
        "\t$(info $(call show,$(OBJS),\"quoted\"))\n",
        "\t$(Q)$(kecho) \"  SYNC    $@\"\n",
        "\tVAR=1 cd build && make -C sub $(shell uname -s)\n",
        "\tif [ -n \"$${HOME}\" ]; then echo ok; else exit 1; fi\n",
        "\tcase $< in a|b) echo $$((1 + 2));; esac\n",
        "endef\n",
        "a((m)    ((g)    (i)    : b\n",
    );
    readings("make", Lang::Makefile, text);
}

/// bash's readings (X-093's scanner): commands (a command's name as the builtins, apart from its
/// arguments, as zsh-syntax-highlighting colors it), options, strings, parameters and expansions,
/// arithmetic, tests, here-documents, `case`, functions, redirections, comments.
#[test]
fn bash() {
    let text = concat!(
        "#!/usr/bin/env bash\n",
        "set -euo pipefail # strict\n",
        "readonly DIR=\"$(cd \"$(dirname \"${BASH_SOURCE[0]}\")\" && pwd)\"\n",
        "declare -A seen=([a]=1 [b]=2)\n",
        "export PATH=\"$HOME/bin:$PATH\" LANG=C\n",
        "usage() {\n",
        "  printf 'usage: %s [-v] file...\\n' \"${0##*/}\" >&2\n",
        "  exit \"${1:-1}\"\n",
        "}\n",
        "function log { echo \"[$(date +%T)] $*\"; }\n",
        "while getopts 'vh' opt; do\n",
        "  case $opt in\n",
        "    v) verbose=1 ;;\n",
        "    h|*) usage 0 ;;\n",
        "  esac\n",
        "done\n",
        "shift $((OPTIND - 1))\n",
        "for f in \"$@\" *.txt; do\n",
        "  [[ -f $f && $f != *.bak ]] || continue\n",
        "  if (( ${#f} > 3 )); then echo \"${f%.txt}\" | tr a-z A-Z; fi\n",
        "done 2>/dev/null\n",
        "cat <<-EOF > \"$DIR/out\"\n",
        "\tname: ${USER}\n",
        "\tEOF\n",
        // the prototype's comment on the opening line keeps the here-document's string
        "cat <<'EOF'\t# literal\n",
        "$x\n",
        "EOF\n",
        "coproc worker { while read -r l; do echo \"$l\"; done; }\n",
        "x=`basename $PWD` y=$'tab\\there' z=~/src\n",
        "arr+=( \"${arr[@]/#/-I}\" ) && echo ${arr[*]:1:2} {a,b}{1..3}\n",
        "trap 'rm -f \"$tmp\"' EXIT; wait $!; exit $?\n",
    );
    readings("bash", Lang::Bash, text);
}

const GIT: [(&str, Lang); 4] = [
    ("git_ignore", Lang::GitIgnore),
    ("git_attributes", Lang::GitAttributes),
    ("git_mailmap", Lang::GitMailmap),
    ("git_link", Lang::GitLink),
];

/// XML's corners, the blocks its scanner was built against (from `tests/exact_lexers.rs`, X-116):
/// declarations, a doctype's internal subset and conditional sections, comments, CDATA, bad names
/// and attributes, references, and parens and sections nested deep.
#[test]
fn xml_examples() {
    let blocks = [
        "<?xml version=\"1.0\" encoding='UTF-8'?>\n<root a=\"1\">text &amp; more</root>\n",
        "<?xml-stylesheet href=\"a.xsl\"?>\n<?php echo 1; ?>\n<?XmL x?>\n<?123?>\n",
        "<!DOCTYPE note SYSTEM \"note.dtd\" [\n  <!ELEMENT note (to,from?,(a|b)*)>\n  <!ELEMENT br EMPTY>\n  <!ATTLIST note id ID #REQUIRED kind (x|y) \"x\" ref IDREFS #IMPLIED>\n  <!ENTITY % param \"value\">\n  <!ENTITY pic SYSTEM \"p.gif\" NDATA gif>\n  <!NOTATION gif PUBLIC \"image/gif\">\n  %param;\n  <!BOGUS x>\n]>\n",
        "<!doctype html>\n<!DOCTYPE>\n<!DOCTYPE a:b PUBLIC \"x\" 'y'>\n",
        "<ns:root xmlns:ns=\"urn:x\" a='1' b=bare c = \"&amp;&#65;&#x41;&bad\">\n",
        "  <!-- a comment -- with -- dashes --->\n  <![CDATA[ raw <text> ]]>\n",
        "  <item key=\"v\"/>text &lt; & more < x\n  <a:b:c d:e:f=\"1\" ?>\n  <bad$name 1x=\"2\" / >\n",
        "  <multi\n    attr=\"v\"\n  >\n</ns:root>\n<!-- open\ncomment -->\n",
        "<a b=\"x <c>\n<a b='open\nstill' c\n=\n'v'>\n</a >\n</ a>\n</a x>\n",
        "<a =\"x\" b/c=1 d=/>\n<a ?x=1 /y>\n<?xml a/b=1 >x?>\n<a b==\"c\">\n",
        "<!DOCTYPE x [\n<![ INCLUDE [\n<!ELEMENT a ((b|c)+, d)*>\n<![%p;[<!ATTLIST a b CDATA #FIXED \"1\">]]>\n]]>\n]>\n",
        "<!DOCTYPE x [ <!ENTITY a \"&#38;&amp;\"> <!-- c --> <?pi x?> <![CDATA[x]]> ]>\n",
        "<!DOCTYPE x [<!ELEMENT a (#PCDATA|b)* > <!ATTLIST a b (c|d|&e;|<) #IMPLIED>]>\n",
        "\u{e9}<\u{e9}l\u{e9} \u{e9}=\"\u{e9}\">&\u{e9};</\u{e9}l\u{e9}>\n",
    ];
    readings_of("xml_examples", Lang::Xml, &blocks);
    let deep = [
        format!("<!DOCTYPE x [<!ELEMENT a {}b", "(".repeat(200)),
        format!("<!DOCTYPE x [{}", "<![[".repeat(60)),
    ];
    readings_of("xml_deep", Lang::Xml, &deep);
}

/// `.env`'s corners (from `tests/exact_lexers.rs`, X-116): `export`, numbers and constants good and
/// bad, quotes across lines, interpolation and escapes, blank and empty blocks.
#[test]
fn dotenv_examples() {
    let blocks = [
        "# comment\nexport DATABASE_URL=\"postgres://${USER}:$PASS@host/db\\n\" # c\n",
        "DEBUG = true\nN=0x1F\nF=1.5e+3\nG=.5\nH=1. 2.x\nI=1.5x 0x1g 12e5 3E-2y a.5 1e\n",
        "S='single $NOT'\nM=\"multi\nline {x} $$y\"\nEXPORTER=null\na=b=c\n",
        "x =  NULL\ny= False\nz=TRUEx\n export\texport x\nmyexportexport=1 reexport\n",
        "A=\"${a $b ${c}} {$$d} \\q \\$ \\\"\"\nB=\"${unclosed\nstill}\" '\nC='a\nb' \"\n",
        "K=\"$\x7f\" ${é} $é1 $_x_ ${1}\"\n\u{e9}=\u{e9} caf\u{e9}=1 =1 ==2 a = b\n",
        "0x=1 0x 1.e5 .e5 1..2 x=1.2.3 x=-1 +2 x=1_000\n",
        "",
        "\n\n",
        "#\n\"\n'\n${\n",
        "  # lead\n \t export A=1\n\t\n   =true\n  ' x\n\t'\n  \"s\n",
    ];
    readings_of("dotenv_examples", Lang::DotEnv, &blocks);
}

/// Git's files' corners (from `tests/exact_lexers.rs`, X-116), every block read as each of the
/// four: patterns and classes, attributes and their values, mailmap names and addresses, `gitdir:`
/// lines.
#[test]
fn git_examples() {
    let blocks = [
        "# build output\n/target/\n!keep.me\n*.log ; not a comment\n**/node_modules\n",
        "docs/[!a-c]*.md\na[]b]c\na[x\n\\#literal \\ \n$HOME/../.cache/./x\nC:/drive ~/home\n   \n",
        "a[\\]b]c [^x] [*?] [ ] [é]\nx\\\ny\\$z\\*\\é \"q\" a:b ./x ../y .z/w.v\n[\n\\\n!\n!!x\n",
        "# attributes\n* text=auto eol=lf\n*.png binary -diff\n",
        "*.rs diff=rust merge=union filter=lfs encoding=UTF-16 whitespace=tab-in-indent,trailing-space\n",
        "\"quoted path\" -text !eol custom=a,b, x=\"q\\\"v\"\n[attr]binary -diff -merge -text\n-bad op\n",
        "path/[ab]*.c foo= bar\nx a=\"open\nx a=, b=,c ,d a=b,,c a==b a=b=c\n !x\n\"[a\" b\n\"a\nb\\\nc d\n",
        "x textual eolx diffx -diff- a-b- a--b _ é=é [ab] [-x] [!x] [a] b\n x\t\ty=\"\\t\\x\" z=\" \"\n",
        "# mailmap\nProper Name <proper@email.xx>\n<proper@email.xx> <commit@email.xx>\n",
        "Proper Name <proper@email.xx> Commit Name <commit@email.xx>\nName Only\n<bad email> x\n",
        "a <b@c.d.e> f ; g\n<<a>> <> <a <a@b@c.d> a\t <x>\nname ;comment <x>\n\r<a>\n",
        "gitdir: ../.git/modules/sub\n  gitdir :C:\\repo\\.git.\ngitdir: ~/x/*\nnotgitdir: x\n",
        "# comment\ngitdir\nx\ngitdir x : y\ngitdir:\ngitdir: a/..\\./b.c.\n gitdir: .\n",
        "a\"b c x\"y=\"z\" \"q\"r s\nab\"[c\" d\n",
        "",
        "\n\n",
    ];
    for (name, lang) in GIT {
        readings_of(&format!("{name}_examples"), lang, &blocks);
    }
}

/// Dockerfile's corners (from `tests/exact_lexers.rs`, X-116): parser directives, `FROM`'s forms,
/// continuations, a string open across lines, instructions bare, in lower and mixed case, `ONBUILD`
/// chains, near-instructions.
#[test]
fn dockerfile_examples() {
    let blocks = [
        "# syntax=docker/dockerfile:1\nARG BASE=rust\nFROM ${BASE}:1.95 AS build\n",
        "FROM rust:1.95 as build\nWORKDIR /src\nCOPY --from=deps /x /y\nRUN cargo build \\\n  --release && \\\n  echo \"done\\n\" 'x'\n# c\n  # c2\n",
        "FROM x\nRUN echo \"open\nnext\nlower\nUPPER\n",
        "FROM x\nonbuild run x\nONBUILD COPY a b\nCMD [\"a\", \"b\"]\nENTRYPOINT [\"x\"]\nMAINTAINER me\n",
        "FROM x\nRUN\nnext line\nCOPY\nx\n",
        "FROM x\nRUN a \\ \nb\n  RUN x\n\tlabel a=b\n",
        "FROM x@sha256:abc\nFROM scratch\nEXPOSE 80\nHEALTHCHECK CMD x\n",
        "from x\nFROM\nFROM \nARG\nRUN 'a\n\nb'\n",
        "FROM x\nONBUILD MAINTAINER x\nONBUILD ONBUILD RUN x\nRUN2 x\nCOPYX y\nonbuild\nONBUILD  \n",
        "FROM x\nONBUILDRUN x\ncopy --from=a b c\nHealthcheck NONE\nstopSignal x\n  Add a b\nOnBuild Cmd x\n",
        "FROM x\nShell [\"a\"]\nvolume /x\nUSER\nlabel\texpose 1\nENTRYPOINT\nMAINTAINERS x\nWORKDIR\tx\n",
        "",
        "\n\n",
        "    env a=b \\\n    && c\nWORKDIR /x\nRUN a \"b\nMAINTAINER John O'Brien\nCOPY --link --from=c d e\n",
        "FROM --platform=$BUILDPLATFORM golang:1.22 AS build\n  from x\n",
    ];
    readings_of("dockerfile_examples", Lang::Dockerfile, &blocks);
}

/// fstab's corners (from `tests/exact_lexers.rs`, X-116): every field's forms, options with and
/// without values, comments after each field, short and long lines.
#[test]
fn fstab_examples() {
    let blocks = [
        "# <file system> <dir> <type> <options> <dump> <pass>\nUUID=ab12\t/\text4\trw,relatime\t0 1\n",
        "LABEL=x /boot vfat rw,fmask=0077,x=,=y,a=b=c 0 2 # c\n/dev/sda1 none swap sw 0 0\n",
        "//srv/share /mnt cifs user=a,pass=b 0 0\n\\\\srv\\x /m smb defaults\nserver:/export /nfs nfs4 _netdev 0 0\n",
        "  sda1  /x  ext4\nabc/def /m\n/a/b/ /c\n/ / / / 1 2\n/x/ y\n\\x/y z\n:a b\na: b\n=a b\nx=y\n",
        "tmpfs /tmp tmpfs defaults 10 20 extra\nproc /proc proc defaults 3 x y\na b c d,e,,f g h # c\n",
        "a #b\na b #c\na b c #d\na b c d #e\na b c d 0 #f\n  # c\n\t\n",
        "a b c d\ne f g\nh i\nj\n",
        "",
        "\n\n",
    ];
    readings_of("fstab_examples", Lang::Fstab, &blocks);
}

/// CMakeCache's corners (from `tests/exact_lexers.rs`, X-116): keys, types and values good and bad,
/// comments.
#[test]
fn cmake_cache_examples() {
    let blocks = [
        "# This is the CMakeCache file.\n//Path to a program.\nCMAKE_AR:FILEPATH=/usr/bin/ar\nK-2:STATIC=\n",
        "  K:BOOL=ON # x\nKEY\n:STRING=a\nK:T==x\nK:STRING;x\nK:A B.c=v\n",
        "x // c\n/x\nK=1\nK\n\n  \nK:\t=1\n# c\n",
        "\u{e9}:INTERNAL=1\nK:a:b/c\\d=\u{e9}\n\t\n",
        "",
        "\n\n",
    ];
    readings_of("cmake_cache_examples", Lang::CMakeCache, &blocks);
}

/// `known_hosts`' corners (from `tests/exact_lexers.rs`, X-116): markers, host patterns with ports,
/// hashed hosts, addresses, key types, keys and comments.
#[test]
fn known_hosts_examples() {
    let blocks = [
        "# c\n  # c\n@revoked [a,b*]:22,1.2.3.4 ssh-rsa AAAAB3Nza+/= my label \n",
        "|1|abcdefghijklmnopqrstuvwxyz0=|abcdefghijklmnopqrstuvwxyz0= ssh-dss AAAAC3x\n",
        "[foo\nbar]x\n[a\n,b\n]:123456,c\n",
        "github.com,140.82.121.4 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl\n",
        "[::1]:22,::ffff:1.2.3.4,fe80::7:8%eth0,1:2:3:4:5:6:7:8 ecdsa-sha2-nistp256 AAAAE2VjZHNh=\n",
        "[!1.2.3.4,::1]x !a*b?c ssh-rsa,ssh-dss x509v3-ssh-rs\"x AAAAB3N\n",
        "@cert-authority *.example.com ssh-rsa AAAAB3NzaC1yc2E== a\x0b\n@revokedX y\n  @revoked z\n",
        "a AAAAB3Nza==ssh-rsa b\n1.2.3.456 1.2.3.4a ::1abg x::1 AAAAB3Nz\x0b a  \n",
        "   \n\n[]\n[]:\n[]:x\n[1.2.3.4]:2\n[,]\n[x*,?]\n",
        "",
    ];
    readings_of("known_hosts_examples", Lang::KnownHosts, &blocks);
}

/// Java properties' corners (from `tests/exact_lexers.rs`, X-116): comments, escaped keys and
/// separators, continuations, empty keys and values.
#[test]
fn properties_examples() {
    let blocks = [
        "# c\n  ! c\na\\ b = x\\ty \\u00e9\\\n  more\nk:v\nk \\\n v\n",
        "key\nkey=\nkey =\nkey  value:x\n=v\n:v\nk\\u12x=y\nk\\\\=v\nk\\=x = y\\\\\n",
        "a = b\\\nc\\\nd\n x = \\x\n\t\tx\t:\ty\n",
        "",
        "\n\n",
    ];
    readings_of("properties_examples", Lang::Properties, &blocks);
}

/// A man page's readings as `man` shows it (X-188): its title and footer, headings at the margin
/// and a subsection's three columns in, a synopsis's command, brackets (one open across lines),
/// bars, placeholders and options with their values; an option list's tags (one compact after
/// another's text, one whose text follows after one blank), options and references in prose
/// (a plural's parentheses not), `$VARIABLE`s, an ENVIRONMENT section's variables, a COMMANDS
/// section's commands; C in a synopsis from its `#include` to the next sentence, a comment open
/// across lines; and groff 1.22's seven-column indent.
#[test]
fn manpage() {
    let text = concat!(
        "LS(1)                            User Commands                            LS(1)\n",
        "\n",
        "NAME\n",
        "     ls - list directory contents\n",
        "\n",
        "SYNOPSIS\n",
        "     ls [OPTION]... [FILE]...\n",
        "     ssh [-46] [-B bind_interface] [-b bind_address | -c cipher_spec\n",
        "         [-D port]] destination [command [argument ...]]\n",
        "     git log [<options>] [<revision-range>] [[--] <path>...]\n",
        "\n",
        "DESCRIPTION\n",
        "     List information about the FILEs (the current directory by default).  Sort\n",
        "     entries alphabetically if none of -cftuvSUX nor --sort is specified, see\n",
        "     dircolors(1), systemd.unit(5) and Archive::Tar(3perl); file(s), g++(1).\n",
        "\n",
        "     -a, --all\n",
        "            do not ignore entries starting with .\n",
        "\n",
        "     --color[=WHEN]\n",
        "            color the output WHEN; more info below\n",
        "\n",
        "     -I, --ignore=PATTERN\n",
        "            do not list implied entries matching shell PATTERN\n",
        "     -o file\n",
        "            write to file.\n",
        "     --help display this help and exit\n",
        "\n",
        "   Exit status:\n",
        "     0      if OK,\n",
        "\n",
        "ENVIRONMENT\n",
        "     LS_COLORS\n",
        "            the colors, from $HOME/.dir_colors\n",
        "\n",
        "COMMANDS\n",
        "     add [-f] <file>\n",
        "            adds a file\n",
        "\n",
        "GNU coreutils 9.12                October 2026                            LS(1)\n",
    );
    let c = concat!(
        "PRINTF(3)                Library Functions Manual                PRINTF(3)\n",
        "\n",
        "SYNOPSIS\n",
        "       #include <stdio.h>\n",
        "\n",
        "       int printf(const char *restrict format, ...);\n",
        "       /* a comment\n",
        "          across lines */\n",
        "\n",
        "   Feature Test Macro Requirements for glibc (see feature_test_macros(7)):\n",
        "\n",
        "       snprintf():\n",
        "           _XOPEN_SOURCE >= 500\n",
        "\n",
        "DESCRIPTION\n",
        "       The functions in the printf() family produce output.\n",
        "\n",
        "Linux man-pages 6.9.1            2024-06-15                       PRINTF(3)\n",
    );
    readings_of("manpage", Lang::Manpage, &[text, c]);
}

/// Markdown as source (X-189): front matter, headings (ATX with a closer, setext, seven `#`s not),
/// lists (bullets, `1.` and `2)`, a task's box plain), quotes, a thematic break, indented code and a
/// list item's continuation, emphasis (nested, across a paragraph's lines, `_` in a word not, an
/// opener without a closer on its line), code spans, strikethrough, links (inline with a title, by
/// reference, an image in a link, a footnote), autolinks and bare links, entities, escapes, a hard
/// break, a table (from its delimiter row), HTML (a block, an inline tag, a comment across lines),
/// a definition, and fences (a language's, one without, a tilde one, one in a quote). The span
/// path shows a fence's code as one raw kind; its language is the run path's.
#[test]
fn markdown() {
    let text = concat!(
        "---\n",
        "title: Notes\n",
        "---\n",
        "# Title #\n",
        "Setext\n",
        "======\n",
        "####### not a heading\n",
        "\n",
        "- item **bold** and _it_ ~~gone~~\n",
        "  - nested `code`\n",
        "1. one\n",
        "2) two\n",
        "* [ ] task\n",
        "\n",
        "> quote *em\n",
        "> across* lines\n",
        "\n",
        "***\n",
        "\n",
        "    indented code\n",
        "\n",
        "snake_case_name, 2*3*4, IR_*LOAD, ***both*** and *.md files\n",
        "[link](https://x.y \"Title\") [ref][r] [![badge](b.svg)](https://c.d) [^1]\n",
        "<https://auto.link> https://bare.link/x. www.example.com me@example.com\n",
        "&amp; &#123; &#x1F; \\* hard  \n",
        "break\n",
        "\n",
        "a | b\n",
        "--|:-:\n",
        "1 | 2\n",
        "\n",
        "<div align=\"center\">\n",
        "  <img src=\"x.png\">\n",
        "</div>\n",
        "\n",
        "text <kbd>Ctrl</kbd> <!-- a comment\n",
        "over lines --> after\n",
        "\n",
        "[r]: https://r.example \"R\"\n",
        "[^1]: A footnote.\n",
        "\n",
        "```rust\n",
        "let s = \"a\n",
        "b\";\n",
        "```\n",
        "~~~\n",
        "raw\n",
        "~~~\n",
        "> ```sh\n",
        "> ls -l\n",
        "> ```\n",
    );
    readings_of("markdown", Lang::Markdown, &[text]);
}

/// What lists, quotes and footnotes hold, and where each ends (X-223).
#[test]
fn markdown_containers() {
    let blocks = [
        "- item\n        its paragraph\nlazily\n\n  - inner\n\n        code\n\n  back in item\n\n    code? no\n",
        "1. one\n    ```ruby\n    def a? = b\n   ```\n   text\n\n   <div>\n   x\nout\n",
        "> - a\n>   > b\n>\n>       code\n>\n> c\n  lazily\n\n      code\n",
        "The year\n2024. was\n---\n- a\n---\n-     code\n",
        "[a]: b\n    \"title\"\n[^1]: note\n[^2]: - other\n\n    its text\n",
        "| a | b |\n|---|---|\n    | c | d |\nrow\n---\n",
        "---\n\n## no front matter\n",
        "---\ntitle: A Draft\n--- abstract\n\ntext\n",
    ];
    readings_of("markdown_containers", Lang::Markdown, &blocks);
}
