use super::*;
use crate::Lang;
use crate::tests::marked;

fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Java, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.to_owned()))
        .collect()
}

fn has(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
}

#[test]
fn declarations() {
    let l = [
        "package org.example.app;",
        "import java.util.List;",
        "import static org.junit.Assert.assertEquals;",
        "@Deprecated",
        "public final class Foo<T extends Comparable<T>> extends Bar implements Baz {",
        "    private static final int MAX = 0x1F;",
        "    public <R> List<R> map(final String name, int... xs) throws IOException {",
        "        return null;",
        "    }",
        "}",
    ];
    has(&l, "package", "keyword.other.package.java");
    has(&l, "org", "entity.name.namespace.java");
    has(&l, "import", "keyword.control.import.java");
    has(&l, "List", "support.class.import.java");
    has(&l, "assertEquals", "support.function.import.java");
    has(
        &l,
        "Deprecated",
        "meta.annotation.java variable.annotation.java",
    );
    has(&l, "class", "storage.type.java");
    has(&l, "Foo", "entity.name.class.java");
    has(&l, "T", "variable.parameter.type.java");
    has(&l, "Bar", "entity.other.inherited-class.java");
    has(
        &l,
        "MAX",
        "variable.other.member.declaration.java entity.name.constant.java",
    );
    has(&l, "map", "entity.name.function.java");
    has(&l, "name", "variable.parameter.java");
    has(&l, "...", "keyword.operator.variadic.java");
    has(&l, "throws", "keyword.declaration.throws.java");
    has(&l, "return", "keyword.control.flow.return.java");
}

/// A field's name where it's declared is a declaration's (FEAT-035), each declarator's, a
/// constant's too, a type that ends its line's on the next line; a local's and a use's
/// aren't.
#[test]
fn field_declarations() {
    const FIELD: &str = "variable.other.member.declaration.java";
    const CONSTANT: &str = "variable.other.member.declaration.java entity.name.constant.java";
    let l = [
        "class A {",
        "    private int count;",
        "    static final int MAX = 3, MIN = 1;",
        "    String name = \"x\", other;",
        "    java.util.List<String> items = new ArrayList<>();",
        "    int[] arr, café;",
        "    Map<String, List<Integer>>",
        "        later;",
        "    @Inject Service service;",
        "    void run() {",
        "        int local = 1;",
        "        this.count = local;",
        "        new Object() { int inner; };",
        "    }",
        "    enum E { ONE, TWO; int code; }",
        "    interface I { int CONST_2 = 1; }",
        "}",
    ];
    for name in [
        "count", "name", "other", "items", "arr", "café", "later", "service", "inner", "code",
    ] {
        has(&l, name, FIELD);
    }
    for name in ["MAX", "MIN", "CONST_2"] {
        has(&l, name, CONSTANT);
    }
    let got = of(&l);
    for name in ["local", "run", "ONE", "TWO", "A", "E", "I"] {
        assert!(
            !got.iter().any(|(t, s)| t == name && s.contains(FIELD)),
            "{name:?} isn't a field's in {got:#?}"
        );
    }
    // `count` in `this.count` isn't a declaration
    assert_eq!(
        got.iter()
            .filter(|(t, s)| t == "count" && s == FIELD)
            .count(),
        1
    );
}

/// An enum's constants run from its body's `{` to `;` or `}`, whatever their case and
/// wherever their line starts, annotated or not; its members after them, and a constant's
/// body's members, are a class's (FEAT-035). bat reads a constant at a line's start only.
#[test]
fn enum_constants() {
    const ENUM: &str = "constant.other.enum.java";
    const FIELD: &str = "variable.other.member.declaration.java";
    let l = [
        "enum A { ONE, TWO; int code; }",
        "enum B { Red, Green }",
        "enum C { Lone }",
        "enum D {",
        "    Alpha,",
        "    Beta(1),",
        "    @Deprecated",
        "    Gamma {",
        "        int inner;",
        "        void run() {}",
        "    },",
        "    /** doc */ DELTA, epsilon",
        "    ;",
        "    private final int value;",
        "    D() {}",
        "}",
        "enum E { ; int only; }",
        "enum F { int bad; }",
    ];
    for name in [
        "ONE", "TWO", "Red", "Green", "Lone", "Alpha", "Beta", "Gamma", "DELTA", "epsilon",
    ] {
        has(&l, name, ENUM);
    }
    for name in ["code", "inner", "value", "only", "bad"] {
        has(&l, name, FIELD);
    }
    has(&l, "run", "entity.name.function.java");
    has(&l, "D", "entity.name.function.constructor.java");
    has(&l, "int", "storage.type.primitive.java");
}

/// Records: the components parameters, the body a class's, the compact constructor; and
/// `record` where it is a name.
#[test]
fn records() {
    let l = [
        "public record Range<T extends Number>(@NotNull T lo, int... hi) implements Foo {",
        "    static final int MAX = 3;",
        "    Range {",
        "        check(lo);",
        "    }",
        "    record Empty() {}",
        "    int size() { return 1; }",
        "    int record;",
        "}",
        "class A { void f() { record Local(String s) {} record = 3; record.go(record); } }",
    ];
    has(&l, "record", "storage.type.java");
    for name in ["Range", "Empty", "Local"] {
        has(&l, name, "entity.name.class.java");
    }
    for name in ["lo", "hi", "s"] {
        has(&l, name, "variable.parameter.java");
    }
    has(&l, "Foo", "entity.other.inherited-class.java");
    has(&l, "Range", "entity.name.function.constructor.java");
    has(&l, "size", "entity.name.function.java");
    has(&l, "record", "variable.other.member.declaration.java");
    let words = of(&l)
        .iter()
        .filter(|(t, s)| t == "record" && s == "storage.type.java")
        .count();
    assert_eq!(words, 3);
}

#[test]
fn sealed_types() {
    const MODIFIER: &str = "storage.modifier.java";
    let l = [
        "public sealed interface Shape permits Circle, a.b.Square {}",
        "non-sealed class Square extends Outer<A, B>.Inner implements Shape {}",
        "public sealed",
        "    abstract class Late {",
        "    private static non-sealed class In {}",
        "    int sealed = non - sealed;",
        "}",
    ];
    has(&l, "sealed", MODIFIER);
    has(&l, "non-sealed", MODIFIER);
    has(&l, "permits", "keyword.declaration.permits.java");
    has(&l, "Circle", "support.class.java");
    has(&l, "Inner", "entity.other.inherited-class.java");
    for name in ["Shape", "Square", "Late", "In"] {
        has(&l, name, "entity.name.class.java");
    }
    has(&l, "sealed", "variable.other.member.declaration.java");
}

/// A switch's arrows, its labels' constants, patterns and guards, `yield`; the same words as
/// names.
#[test]
fn switches() {
    const ARROW: &str = "storage.type.function.anonymous.java";
    const PARAMETER: &str = "variable.parameter.java";
    let l = [
        "class A { int f() { return switch (x) {",
        "  case 3 -> 1;",
        "  case FOO, Bar -> { yield 2; }",
        "  case Circle c when c.r() > 3 -> 4;",
        "  case Point(int px, Pair(var py, _)) -> px;",
        "  case",
        "    BAZ -> 5;",
        "  case null, default -> x;",
        "}; }",
        "void g() { yield = when(a).then(b); foo(switch (q) { case Red: h(y -> y); }); } }",
    ];
    let got = of(&l);
    let count =
        |text: &str, scopes: &str| got.iter().filter(|(t, s)| t == text && s == scopes).count();
    assert_eq!(count("->", ARROW), 7);
    for name in ["FOO", "Bar", "BAZ", "Red"] {
        has(&l, name, "constant.other.java");
    }
    for name in ["c", "px", "py", "_", "y"] {
        has(&l, name, PARAMETER);
    }
    for name in ["Circle", "Point", "Pair"] {
        has(&l, name, "support.class.java");
    }
    assert_eq!(count("yield", "keyword.control.flow.yield.java"), 1);
    assert_eq!(count("when", "keyword.control.conditional.when.java"), 1);
    has(&l, "when", "variable.function.java");
    has(&l, "default", "keyword.control.conditional.default.java");
    has(&l, "{", "punctuation.section.block.begin.java");
}

/// A lambda in parentheses that go on after it, and one whose parameters close on a later line.
#[test]
fn lambdas_in_parentheses() {
    let l = [
        "class A { Object o = (c ? (x) -> a(x) : (y) -> b);",
        "  void f() { if (d.on()) d.log(() -> \"s\"); given((h).g(any())).will((T) () -> 1);",
        "    foo((String s,",
        "      int i) -> {",
        "        bar(); });",
        "} }",
    ];
    for name in ["x", "y"] {
        has(&l, name, "variable.parameter.java");
    }
    for name in ["on", "g", "bar"] {
        has(&l, name, "variable.function.java");
    }
    has(&l, "->", "storage.type.function.anonymous.java");
}

/// Valid code that bat's grammar marks `invalid`: none is here; what's broken still is.
#[test]
fn valid_code_is_not_illegal() {
    let l = [
        "/** See <a href=",
        " * \"https://example.com\">it</a>, new ArrayList<>(). */",
        "class A<@N T extends @N Object> extends @N B {",
        "  Outer<A, B>.Inner in; byte @Nullable [] raw; List<@N String> l;",
        "  void f(Outer<A, B>.Inner a, Object @N [] b, String @N ... c, Map<A,",
        "      B>.Entry d) {",
        "    boolean t = A < B; if (A < b && c > D) return; if (N <= 3) return;",
        "    x = t._1 + p._2(); y = new int[n = 3]; z = new @N Object[] { 1 };",
        "    foo(switch (x) { default -> 1; }, bar(1,",
        "        2)); // <% %>",
        "    s = switch (x) {",
        "      case A a -> { }",
        "      case B b -> { }",
        "    };",
        "  }",
        "}",
    ];
    let got = of(&l);
    let bad: Vec<_> = got.iter().filter(|(_, s)| s.contains("illegal")).collect();
    assert!(bad.is_empty(), "{bad:?}");
    for name in ["in", "raw", "l"] {
        has(&l, name, "variable.other.member.declaration.java");
    }
    for name in ["a", "b", "c", "d"] {
        has(&l, name, "variable.parameter.java");
    }
    has(
        &l,
        "https://example.com",
        "comment.block.documentation.javadoc text.html.javadoc string.quoted.double.html",
    );
    has(
        &["class A { void f() { g(1; } }"],
        ";",
        "invalid.illegal.stray-terminator-end",
    );
}

/// Whatever a form holds, the code after it reads as it does alone.
#[test]
fn what_follows_a_form_reads_as_alone() {
    const AFTER: &str =
        "@A(b = 1) final class X<T> extends Y { int x = f(1); void g(int z) {} } // it";
    let alone = of(&[AFTER]);
    for form in [
        "record R(int a) {}",
        "record R<T>(\n  int a,\n  int b\n) implements\n  B {\n}",
        "sealed interface S\n  permits A,\n  B {}",
        "class A { int[] a = new int[n = 3]; }",
        "class A { void f() { switch (x) { case A a -> { } case B b -> { } default -> { } } } }",
        "class A { void f() { foo(switch (x)\n { case 1 -> 2; }); } }",
        "class A { Object[] o = { (L) t -> new X(), (L) t -> new X(), 1 }; }",
        "class A { boolean f() { return A < b\n && c > d; } }",
        "class A { // <% %>\n}",
        "/// {@link Foo\n/// <a href=\"x\n/// ```\n/// List<String> \"\n/// ```",
        "/// ```\n/// left open",
        "/// @param <T> it */ x",
        // annotations past the levels kept, one left open
        "class A { @X(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(@B(1))))))))))))))))))))))))))))) int x; }",
        "class A { @X({{{{{{{{{{{{{{{{{{{{{{{{{{{{{{1}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}) int x; }",
        "class A { @X(a = { (1 ; int x; }",
        "class A { @X(a = 1 class B { } }",
        "class A { int f() default @B(1; }",
        "void main() {\n}",
    ] {
        let lines: Vec<&str> = form.split('\n').chain([AFTER]).collect();
        let got = of(&lines);
        assert!(got.ends_with(&alone), "after {form:?}: {got:#?}");
    }
}

/// A file without a class (Java 25) and a part of a class: methods are declared, calls aren't.
#[test]
fn methods_at_the_top_level() {
    let l = [
        "import module java.base;",
        "void main() { println(name()); }",
        "java.util.List<String> names(int n) { return null; }",
        "String name() { return \"\"; }",
        "public Foo(int size) {",
        "}",
        "Foo.bar(x); int y = baz(1);",
    ];
    has(&l, "module", "keyword.control.import.module.java");
    has(&l, "void", "storage.type.void.java");
    for name in ["main", "names", "name"] {
        has(&l, name, "entity.name.function.java");
    }
    has(&l, "Foo", "entity.name.function.constructor.java");
    for name in ["n", "size"] {
        has(&l, name, "variable.parameter.java");
    }
    for name in ["println", "bar", "baz"] {
        has(&l, name, "variable.function.java");
    }
}

#[test]
fn markdown_doc_comments() {
    const DOC: &str = "comment.block.documentation.javadoc text.html.javadoc";
    let l = [
        "/// The `List<String>` of {@code x} and [Foo#bar(int)].",
        "/// ```",
        "/// Map<A> m;",
        "/// ```",
        "/// @param n it",
        "class A {} /// not one",
        "//// nor this",
    ];
    has(
        &l,
        "///",
        "comment.block.documentation.javadoc punctuation.definition.comment.begin.javadoc",
    );
    for code in ["`List<String>`", "x", " Map<A> m;"] {
        has(&l, code, &format!("{DOC} markup.raw.javadoc"));
    }
    has(
        &l,
        "Foo#bar(int)",
        &format!("{DOC} markup.underline.link.javadoc"),
    );
    has(&l, "n", &format!("{DOC} variable.parameter.javadoc"));
    has(&l, "/ not one", "comment.line.double-slash.java");
    has(&l, "// nor this", "comment.line.double-slash.java");
}

#[test]
fn escapes() {
    let l = [r#"class A { char c = '\u0027', d = '\101'; String s = "\uu00e9A\478\t"; }"#];
    for (text, quotes) in [
        (r"\u0027", "single"),
        (r"\101", "single"),
        (r"\uu00e9", "double"),
        (r"\47", "double"),
        (r"\t", "double"),
    ] {
        let scopes = format!("string.quoted.{quotes}.java constant.character.escape.java");
        has(&l, text, &scopes);
    }
}

/// Lines of one form over and over take time in proportion to their length.
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_stay_linear() {
    for form in [
        "(",
        "(a, ",
        "(@A(",
        "A<",
        "A<b.",
        "((x) -> ",
        "case A, ",
        "@A.b ",
        "/// `",
        "sealed ",
        "record ",
        "A<@N ",
        "A < ",
        "MAX<",
        "MAX < ",
        "T<T<",
        "a.b.",
        "a.b.C.",
        "/** <a ",
        "/** {@link ",
        "/** {@link a(",
        "/** {@code {",
        "/// `` ` ",
        "/// [a",
        "/** <!--",
        "/** <a b=\"",
        "@A(\"",
        "new A[",
        "\"\\",
        "\"\"\"\"",
        "case (",
        "x instanceof ",
        "{ ",
        "f(\"a\", ",
        "import a.",
        "class A<",
        "class A { B ",
        "a::",
        "m.compile(\"(",
        "prepareStatement(\"SELECT ",
        "module a.",
        "yield ",
        "(a) -> ",
        "} ",
        ") ",
        "1.",
        "0x",
        "&amp",
    ] {
        let (short, long) = (form.repeat(4_000), form.repeat(16_000));
        let lex = |line: &str| {
            let mut spans = Vec::new();
            crate::lex(Lang::Java, line, &mut crate::State::default(), &mut spans);
            std::hint::black_box(spans.len());
        };
        crate::tests::assert_linear(form, || lex(&short), || lex(&long));
    }
}

#[test]
fn code_and_numbers() {
    let l = [
        "class A { void f() {",
        "  var x = new ArrayList<>(); x.add(1.5e3f); y += 0b1010L | 017 ^ 1_000;",
        "  list.forEach(e -> System.out.println(e)); Foo::bar; String.class;",
        "  if (a instanceof B && !c) throw new IllegalStateException(\"x\\n\");",
        "} }",
    ];
    has(&l, "var", "storage.type.var.java");
    has(&l, "new", "keyword.other.storage.new.java");
    has(&l, "ArrayList", "support.class.java");
    has(&l, "<>", "punctuation.definition.generic.diamond.java");
    has(&l, "add", "variable.function.java");
    has(&l, "5e3", "constant.numeric.float.decimal.java");
    has(
        &l,
        "f",
        "constant.numeric.float.decimal.java storage.type.numeric.java",
    );
    has(
        &l,
        "0b",
        "constant.numeric.integer.binary.java punctuation.definition.numeric.binary.java",
    );
    has(&l, "e", "variable.parameter.java");
    has(&l, "->", "storage.type.function.anonymous.java");
    has(&l, "bar", "variable.function.reference.java");
    has(&l, "class", "variable.language.java");
    has(&l, "instanceof", "keyword.operator.word.instanceof.java");
    has(
        &l,
        "\\n",
        "string.quoted.double.java constant.character.escape.java",
    );
}

#[test]
fn javadoc() {
    let l = [
        "/**",
        " * Some <b>bold</b> {@code x < y} and {@link Foo#bar(int) label} &lt;.",
        " * @param x the value",
        " */",
    ];
    has(
        &l,
        "*",
        "comment.block.documentation.javadoc text.html.javadoc punctuation.definition.comment.javadoc",
    );
    has(
        &l,
        "b",
        "comment.block.documentation.javadoc text.html.javadoc entity.name.tag.html",
    );
    has(
        &l,
        "x < y",
        "comment.block.documentation.javadoc text.html.javadoc markup.raw.javadoc",
    );
    has(
        &l,
        "Foo#bar(int)",
        "comment.block.documentation.javadoc text.html.javadoc markup.underline.link.javadoc",
    );
    has(
        &l,
        "x",
        "comment.block.documentation.javadoc text.html.javadoc variable.parameter.javadoc",
    );
    has(
        &l,
        "*/",
        "comment.block.documentation.javadoc punctuation.definition.comment.end.javadoc",
    );
}

#[test]
fn regexes_in_strings() {
    const RE: &str = "string.quoted.double.java";
    let l = [
        "class A {",
        r#"  static final Pattern P = Pattern.compile("^(?<y>\\d{4})\\.\"[\\w&&[^_]]++$", Pattern.CASE_INSENSITIVE);"#,
        r#"  @Pattern(regexp = "[a-z]+(?i:x)")"#,
        r#"  String f(String s) { return s.replaceAll("\\s{2,}", "\\$1").split("\\\\")[0] + s.concat("a+"); }"#,
        "}",
    ];
    has(&l, "^", &format!("{RE} keyword.control.anchor.regexp"));
    has(&l, "y", &format!("{RE} entity.name.other.group.regexp"));
    has(
        &l,
        r"\\d",
        &format!("{RE} constant.other.character-class.escape.backslash.regexp"),
    );
    has(
        &l,
        "4",
        &format!("{RE} keyword.operator.quantifier.regexp constant.literal.numeric.regexp"),
    );
    // the host's escape between the regex's tokens
    has(&l, r#"\""#, &format!("{RE} constant.character.escape.java"));
    has(
        &l,
        "&&",
        &format!(
            "{RE} constant.other.character-class.set.regexp keyword.operator.intersection.regexp"
        ),
    );
    has(
        &l,
        "++",
        &format!("{RE} keyword.operator.quantifier.regexp"),
    );
    has(&l, "$", &format!("{RE} keyword.control.anchor.regexp"));
    // in an annotation
    has(
        &l,
        "z",
        &format!(
            "meta.annotation.java {RE} constant.other.character-class.set.regexp constant.other.character-class.range.regexp"
        ),
    );
    has(
        &l,
        "?i",
        &format!("meta.annotation.java {RE} keyword.other.option-toggle.regexp"),
    );
    // the first argument only; an escaped `\`; not any call's
    has(
        &l,
        "2",
        &format!("{RE} keyword.operator.quantifier.regexp constant.literal.numeric.regexp"),
    );
    let got = of(&[l[3]]);
    assert!(
        !got.iter().any(|(t, s)| t == "$1" && s.contains("regexp")),
        "{got:?}"
    );
    has(
        &l,
        r"\\\\",
        &format!("{RE} constant.character.escape.backslash.regexp"),
    );
    assert!(
        !got.iter().any(|(t, s)| t == "+" && s.contains("regexp")),
        "{got:?}"
    );
}

#[test]
fn text_blocks() {
    const TB: &str = "string.quoted.triple.java";
    let l = [
        "class A {",
        r#"  String s = """"#,
        r#"    a "q" "" \n \"""
"#
        .trim_end(),
        r#"    int x = 1; \"#,
        r#"    """;"#,
        "  int y;",
        "}",
    ];
    has(
        &l,
        r#"""""#,
        &format!("{TB} punctuation.definition.string.begin.java"),
    );
    has(&l, r#"    a "q" "" "#, TB);
    has(&l, r"\n", &format!("{TB} constant.character.escape.java"));
    // `\"` then `""`, not the end
    has(&l, r#"\""#, &format!("{TB} constant.character.escape.java"));
    has(&l, r#"    int x = 1; "#, TB);
    // a `\` at a line's end joins the next
    has(&l, r"\", &format!("{TB} constant.character.escape.java"));
    has(
        &l,
        r#"""""#,
        &format!("{TB} punctuation.definition.string.end.java"),
    );
    has(&l, "int", "storage.type.primitive.java");
}

#[test]
fn sql_in_strings() {
    const DQ: &str = "string.quoted.double.java";
    const TB: &str = "string.quoted.triple.java";
    const AN: &str = "meta.annotation.java string.quoted.double.java";
    let l = [
        "class A {",
        "  // language=SQL",
        r#"  static final String Q = "SELECT a FROM t WHERE b = \"x\"";"#,
        r#"  @Language("PostgreSQL")"#,
        r#"  String q = """"#,
        r#"    DELETE FROM t /* a"#,
        r#"    */ WHERE c = 'x' -- d"#,
        r#"    """;"#,
        r#"  @Query("UPDATE u SET n = ?1")"#,
        r#"  @NamedQuery(name = "HAVING", query = "SELECT n FROM N")"#,
        "  void f() {",
        "    var ps = conn.prepareStatement(",
        r#"      "SELECT id " +"#,
        r#"      "FROM users WHERE id = ? AND n = :n", "ORDER");"#,
        r#"    jdbcTemplate.update("INSERT INTO t"); doc.select("UNION"); s.concat("LIMIT");"#,
        r#"    String p = "GROUP";"#,
        "  }",
        "}",
    ];
    has(&l, "SELECT", &format!("{DQ} keyword.other.DML.sql"));
    // the host's escape between SQL's tokens
    has(&l, r#"\""#, &format!("{DQ} constant.character.escape.java"));
    // a text block's SQL, its comment across lines, a line comment to its line's end
    has(&l, "DELETE", &format!("{TB} keyword.other.DML.sql"));
    has(&l, "    */", &format!("{TB} comment.block.c"));
    has(&l, "WHERE", &format!("{TB} keyword.other.DML.sql"));
    has(&l, " d", &format!("{TB} comment.line.double-dash.sql"));
    has(&l, "UPDATE", &format!("{AN} keyword.other.DML.sql"));
    // JPA's positional parameter, JDBC's `?`, a named one (X-129)
    has(&l, "?1", &format!("{AN} constant.other.placeholder.sql"));
    // `query =`'s value, not `name =`'s
    has(&l, "HAVING", AN);
    has(&[l[9]], "SELECT", &format!("{AN} keyword.other.DML.sql"));
    // a call's first argument, over lines and `+`; not its second
    has(&l, "FROM", &format!("{DQ} keyword.other.DML.sql"));
    has(&l, "?", &format!("{DQ} constant.other.placeholder.sql"));
    has(&l, ":n", &format!("{DQ} constant.other.placeholder.sql"));
    has(&l, "ORDER", DQ);
    has(&l, "INSERT INTO", &format!("{DQ} keyword.other.DML.sql"));
    // jsoup's `select`, any call, a plain string
    for w in ["UNION", "LIMIT", "GROUP"] {
        has(&l, w, DQ);
    }
}

/// A block lexes as its lines one at a time: every field a line hands the next, frames of every kind past the levels
/// kept, popped back below them.
#[test]
fn a_block_lexes_as_its_lines() {
    let deep = "( { [ new A[ f(@B( ".repeat(9);
    let close = ") ) ] ] } ) ".repeat(12);
    let text = format!(
        "/** a {{@code {{ b\n * }} c}} {{@link\n * Foo#a(b) d}} <a href=\"x\n * y\" z='\n'> <!-- q\n --> */\n\
         /// ```\n/// a\n/// ```\nenum E<T extends A &\n B> implements\n C<D> {{ X(1,\n 2) {{ int a; }},\n Y; }}\n\
         record R(int a,\n @N(b =\n \"c\", d = {{ 1,\n 2 }}) int e) {{ R {{ }} int m() default\n 3; }}\n\
         class C {{\n void\n f\n (A<B,\n C> x)\n throws\n D {{ switch (x) {{ case A a when\n b -> c; case\n B: d(new\n E(1)\n {{ int y; }}); }} }}\n\
         // language=SQL\n String s\n = \"\"\"\n SELECT /* a\n */ b -- c\n \"\"\"; String t = \"\"\"\n a\\\n \"\"\";\n /* a\n b */\n\
         int z = {deep}\n {deep}\n {close}\n{close}\n; }}\n}}\n module a.b {{ exports c to\n d,\n e; provides F with\n G; }}\n"
    );
    let (mut state, mut one) = (State::default(), Vec::new());
    for l in text.lines() {
        let mut spans = Vec::new();
        crate::lex(Lang::Java, l, &mut state, &mut spans);
        one.push(spans);
    }
    let (mut carried, mut all, mut v) = (State::default(), Vec::new(), Vec::new());
    block(&mut carried, &mut v, &mut |c| {
        for l in text.lines() {
            all.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    for (i, l) in text.lines().enumerate() {
        assert_eq!(all[i], one[i], "line {i}: {l}");
    }
    assert_eq!(carried, state);
}

/// What the scanner reads where the one before it didn't (X-251).
#[test]
fn readings_of_adas_own() {
    const DECLARED: &str = "entity.name.function.java";
    const CALL: &str = "variable.function.java";
    const CLASS: &str = "support.class.java";
    let l = [
        "class A<T extends Outer.Inner<T>> extends B {",
        "  static byte[] RC4(int N) { return HttpRequest.GET(N); }",
        "  A",
        "      (int size, List<int[]> rest) { }",
        "  @Override public void next",
        "      (Map<K, V> each) { }",
        "  DTO dto = Mapper.<DTO>of(DTO::new); boolean b = Position.y - Radius < Boundary.y, c;",
        "  void f() { if (o instanceof final Foo f) g(Direction.N, java.util.UUID.randomUUID(), byte.class); }",
        "  int[][] m = { { 1 }, new int[a[0]] }, last;",
        "  Object v = switch (x) { case B.C -> 1; default -> { yield 2; } }",
        "  private int healed;",
        "}",
    ];
    has(&l, "RC4", DECLARED);
    has(&l, "GET", CALL);
    for name in ["size", "rest", "each"] {
        has(&l, name, "variable.parameter.java");
    }
    has(&l, "DTO", CLASS);
    has(&l, "Radius", CLASS);
    has(&l, "<", "keyword.operator.comparison.java");
    has(&l, "Foo", CLASS);
    has(&l, "N", "constant.other.java");
    has(&l, "util", "support.type.package.java");
    has(&l, "UUID", CLASS);
    for name in ["dto", "c", "last", "healed"] {
        has(&l, name, "variable.other.member.declaration.java");
    }
    let got = of(&l);
    let braces = got
        .iter()
        .filter(|(t, s)| t == "{" && s.contains("braces"))
        .count();
    assert_eq!(braces, 2, "{got:#?}");
}

/// Javadoc's text that is no HTML, tags bat has none of, a tag's text over lines, and code that holds an `@` first.
#[test]
fn javadoc_of_adas_own() {
    const DOC: &str = "comment.block.documentation.javadoc text.html.javadoc";
    let l = [
        "/**",
        " * A List<String> of Class<T>, <code>x</code><BR> by <me@example.com>",
        " * <pre>{@code",
        " *   @Override",
        " *   void f() { }",
        " * }</pre> {@return the {@code y} of it} {@snippet : z }",
        " * @implNote note",
        " * @spec <a href=x>y</a>",
        " */",
        "int after;",
    ];
    let got = of(&l);
    for text in ["String", "T", "me"] {
        assert!(
            !got.iter().any(|(t, s)| t == text && s.contains("tag")),
            "{got:#?}"
        );
    }
    for name in ["code", "BR", "pre", "a"] {
        has(&l, name, &format!("{DOC} entity.name.tag.html"));
    }
    for raw in ["@Override", "void f() { }", "y", ": z "] {
        has(&l, raw, &format!("{DOC} markup.raw.javadoc"));
    }
    for tag in ["return", "implNote", "spec"] {
        has(
            &l,
            tag,
            &format!("{DOC} keyword.other.documentation.javadoc"),
        );
    }
    has(&l, "int", "storage.type.primitive.java");
}
