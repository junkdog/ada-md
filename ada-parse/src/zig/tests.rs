//! Zig's scanner's tests (X-173): its readings, each departure from bat's grammar among them, the
//! state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::marked;

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line) and the state after it.
fn lines(text: &str) -> Vec<(Vec<crate::Span>, State)> {
    let mut state = State::default();
    let mut out = Vec::new();
    for l in text.lines() {
        let mut spans = Vec::new();
        line(l.as_bytes(), &mut state, &mut Out::new(&mut spans));
        let mut at = 0;
        for s in &spans {
            assert!(
                s.start as usize >= at && s.end >= s.start && s.end as usize <= l.len(),
                "{l:?}: {spans:?}"
            );
            at = s.end as usize;
        }
        out.push((spans, state));
    }
    out
}

/// The tokens' texts and scopes, `.zig` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Zig, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".zig", "")))
        .collect()
}

fn has(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
}

/// Every `text` in `lines` is of `scopes`, and there is one.
fn all(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    has(lines, text, scopes);
    assert!(
        got.iter().all(|(t, s)| t != text || s == scopes),
        "every {text:?} as {scopes:?} in {got:#?}"
    );
}

const FIELD: &str = "variable.other.member.declaration";
const LITERAL: &str = "constant.language.enum";
const TYPE: &str = "storage.type";
const DQ: &str = "string.quoted.double";

#[test]
fn types_where_the_grammar_has_one() {
    let l = [
        "fn f(a: std.mem.Allocator, b: []const Foo, comptime C: type) !Foo.Bar {",
        "    const x: ?*const Thing(Foo, other.Kind) = y;",
        "    var z: [LEN]Elem align(16) = undefined;",
        "}",
    ];
    for t in [
        "std.mem.Allocator",
        "Foo",
        "type",
        "Foo.Bar",
        "Thing",
        "other.Kind",
        "Elem",
    ] {
        all(&l, t, TYPE);
    }
    all(&l, "LEN", "variable.constant");
    all(&l, "C", "variable.parameter");
    all(&l, "align", "storage.modifier");
    has(&l, "y", "variable");
    // past the type, code: a capitalized name is a name
    let l = ["var a: A = A{ .x = B.init() };"];
    has(&l, "A", TYPE);
    has(&l, "A", "entity.name.type");
    has(&l, "B", "entity.name.type");
    // the primitives wherever they stand, any width of an integer, but not a member's name
    let l = ["foo(u8, @as(i1024, x), bool, anyopaque, c_int); a.type = b.void;"];
    for t in ["u8", "i1024", "bool", "anyopaque", "c_int"] {
        all(&l, t, TYPE);
    }
    all(&l, "type", "variable");
    all(&l, "void", "variable");
    all(&["u8x = u + i32_;"], "u8x", "variable");
}

#[test]
fn signatures() {
    let l = [
        "pub extern \"c\" fn puts(s: [*:0]const u8, ...) callconv(.c) c_int;",
        "fn g(",
        "    self: *Self,",
        "    cb: *const fn (u32, Foo) anyerror!void,",
        "    noalias p: []u8,",
        ") align(4) callconv(.{ .x86_64_sysv = .{} }) error{ OutOfMemory, Bad }!Self {",
        "    run: while (true) {}",
        "}",
    ];
    all(&l, "puts", "entity.name.function");
    all(&l, "g", "entity.name.function");
    for p in ["s", "self", "cb", "p"] {
        all(&l, p, "variable.parameter");
    }
    all(&l, "Foo", TYPE);
    all(&l, "Self", TYPE);
    all(&l, "callconv", "storage.modifier");
    all(&l, ".c", LITERAL);
    all(&l, "OutOfMemory", "entity.name.error");
    all(&l, "Bad", "entity.name.error");
    // the body is a block: a label in it
    all(&l, "run", "entity.name.label");
}

#[test]
fn containers() {
    let l = [
        "const P = extern struct { x: f32 = 0, type: u8, fn f() void {} };",
        "const B = bitpack struct(u8) { a: u1 };",
        "const E = enum(u8) { red, green = 2, @\"or\", _, fn g() void {} };",
        "const U = union(enum) { none, some: i32 };",
        "const T = struct { u32, Foo };",
        "const O = opaque {};",
        "const Err = error{ Bad, Worse } || Other;",
        "const Alias = []const u8;",
        "const lower = packed union { v: u32 };",
    ];
    all(&l, "P", "entity.name.struct");
    all(&l, "B", "entity.name.struct");
    all(&l, "bitpack", "storage.modifier");
    all(&l, "U", "entity.name.union");
    all(&l, "O", "entity.name.type.alias");
    all(&l, "Err", "entity.name.error.set");
    all(&l, "Alias", "entity.name.type.alias");
    all(&l, "lower", "entity.name.union");
    for f in [
        "x", "type", "a", "red", "green", "@\"or\"", "none", "some", "v",
    ] {
        has(&l, f, FIELD);
    }
    all(&l, "_", "variable");
    // a tuple's members are types
    all(&l, "Foo", "entity.name.type");
    has(&l, "f", "entity.name.function");
    // a file is a container
    all(&["allocator: Allocator,"], "allocator", FIELD);
}

/// A name that only brings in what is defined elsewhere isn't a definition (`o` lists those).
#[test]
fn names_brought_in() {
    let l = [
        "const Foo = @import(\"foo.zig\").Foo;",
        "const Self = @This();",
        "const Allocator = std.mem.Allocator;",
        "const Gpa = std.heap.DebugAllocator;",
        "const Max: usize = 4;",
        "const IID_IUnknown = guid(1);",
        "const X: type = u8;",
    ];
    for t in ["Foo", "Self", "Allocator"] {
        has(&l, t, "entity.name.type");
    }
    has(&l, "Gpa", "entity.name.type.alias");
    has(&l, "X", "entity.name.type.alias");
    has(&l, "Max", "variable");
    has(&l, "IID_IUnknown", "variable.constant");
}

#[test]
fn literals_members_and_labels() {
    let l = [
        "const y: Y = .{ .a = 1, .b = .two, .c = .init(x), .@\"d e\" = .@\"f\" };",
        "if (x == .y) .yes else .no;",
        "for (xs) |v| .each;",
        "sw: switch (x) { .p, .q => continue :sw .r, else => break :sw }",
        "const z = blk: { break :blk .val; };",
        "foo",
        "    .bar()",
        "    .baz;",
        "x[a.b..c :0] = p.*.q.?.r;",
    ];
    for t in [
        ".two", ".@\"f\"", ".y", ".yes", ".no", ".each", ".p", ".q", ".r", ".val",
    ] {
        all(&l, t, LITERAL);
    }
    for t in ["a", "b", "c", "@\"d e\""] {
        has(&l, t, "variable.other.member");
    }
    all(&l, "init", "variable.function");
    all(&l, "bar", "variable.function");
    // a chain's member on a line of its own: what the line before left carries
    all(&l, "baz", "variable");
    all(&l, "sw", "entity.name.label");
    all(&l, "blk", "entity.name.label");
    all(&l, "q", "variable");
    all(&l, "r", "variable");
    // a sentinel's name is no label
    all(&["var b: [n:0]u8 = undefined;"], "n", "variable");
}

/// What left the language, and what is new in it, is a keyword only where it stands as one.
#[test]
fn soft_keywords() {
    let l = [
        "usingnamespace foo;",
        "const t = async f();",
        "await t;",
        "try io.async(work, .{});",
        "fut.await(io);",
        "const bitpack = 1;",
        "async = 2;",
    ];
    has(&l, "usingnamespace", "keyword.other.usingnamespace");
    has(&l, "async", "keyword.control.async");
    has(&l, "await", "keyword.control.async");
    has(&l, "async", "variable.function");
    has(&l, "await", "variable.function");
    all(&l, "bitpack", "variable");
    has(&l, "async", "variable");
}

#[test]
fn operators() {
    let l =
        ["a +%= b; c *| d; e <<|= f; g ++ h ** i; j => k; l -|= m; n >>= o; p <<| q; !r != -%s;"];
    for t in ["+%=", "<<|=", "-|=", ">>="] {
        all(&l, t, "keyword.operator.assignment");
    }
    for t in ["*|", "++", "**", "-%"] {
        all(&l, t, "keyword.operator.arithmetic");
    }
    all(&l, "=>", "keyword.operator.other");
    all(&l, "<<|", "keyword.operator.bitwise");
    all(&l, "!=", "keyword.operator.logical");
}

#[test]
fn numbers() {
    let l = ["1_000 0xFF_ff 0o17 0b1_0 1.5e-10 0x1.8p+3 1e9 0..n 1...5 2.field"];
    all(&l, "1_000", "constant.numeric.integer");
    all(&l, "0xFF_ff", "constant.numeric.integer.hexadecimal");
    all(&l, "0o17", "constant.numeric.integer.octal");
    all(&l, "0b1_0", "constant.numeric.integer.binary");
    all(&l, "1.5e-10", "constant.numeric.float");
    all(&l, "0x1.8p+3", "constant.numeric.float.hexadecimal");
    all(&l, "1e9", "constant.numeric.float");
    all(&l, "0", "constant.numeric.integer");
    all(&l, "..", "keyword.operator.other");
    all(&l, "...", "keyword.operator.other");
    all(
        &["x - 0xe-1"],
        "0xe",
        "constant.numeric.integer.hexadecimal",
    );
}

#[test]
fn strings_and_comments() {
    let escape = format!("{DQ} constant.character.escape");
    let l = [r#"a("\n"); b("\x41"); c("\u{1F600}"); d("\q"); e("\u{}"); f("\x4"); g("é\"")"#];
    for t in [r"\n", r"\x41", r"\u{1F600}", r#"\""#] {
        all(&l, t, &escape);
    }
    for t in [r"\q", r"\u", r"\x"] {
        all(&l, t, &format!("{DQ} invalid.illegal.character"));
    }
    let l = [r"'a' '\'' '要' '\u{41}'"];
    has(&l, "'a'", "string.quoted.single");
    has(&l, "'要'", "string.quoted.single");
    has(&l, r"\'", "string.quoted.single constant.character.escape");
    // an open one ends with its line (bat runs it to the file's end)
    for open in ["\"open", "'x", "\"a\\"] {
        all(&[open, "const after = 1;"], "after", "variable");
    }
    // no escape in a multiline string
    let l = [r"\\a \n {d}", "    ;"];
    all(&l, r"\\a \n {d}", "string.quoted.other");
    all(&["//! m"], "//! m", "comment.line.documentation");
    all(&["/// d"], "/// d", "comment.line.documentation");
    all(&["//// n"], "//// n", "comment.line");
    all(&["//"], "//", "comment.line");
}

#[test]
fn placeholders() {
    let of = |s: &str| format!("{s} constant.other.placeholder");
    let l = [
        r#"print("{} {s} {d:0>2} {[name]s} {?any} {x:.[1]} {{}} { a } {", .{});"#,
        r#"log.err("{t}", .{e}); my.call("{f}", .{x}); other("{z}"); err("{w}");"#,
        "try w.print(",
        r"    \\const {s} = {{",
        "    \\\\  \"q\": {d}",
        ", .{ \"{no}\", 1 });",
    ];
    for t in [
        "{}",
        "{d:0>2}",
        "{[name]s}",
        "{?any}",
        "{x:.[1]}",
        "{t}",
        "{f}",
    ] {
        all(&l, t, &of(DQ));
    }
    has(&l, "{s}", &of(DQ));
    has(&l, "{s}", &of("string.quoted.other"));
    has(&l, "{d}", &of("string.quoted.other"));
    has(&l, "{{", "string.quoted.other constant.character.escape");
    // no arguments after it and no call that takes one; a tuple's string is no format
    all(&l, "\"{z}\"", DQ);
    all(&l, "\"{w}\"", DQ);
    all(&l, "\"{no}\"", DQ);
}

#[test]
fn sql() {
    let l = [
        r#"try db.exec("DELETE FROM t WHERE a = \"b\"", .{});"#,
        "try conn.query(",
        r"    \\",
        r"    \\SELECT a -- note",
        r"    \\FROM 'x",
        r"    \\y' ORDER BY b",
        ", .{});",
        "_ = c.sqlite3_exec(db, \"PRAGMA foo\", null);",
        r#"shell.exec("git commit {s}", .{m}); try db.exec("ls SELECT");"#,
    ];
    let sql = |t: &str, host: &str| {
        let got = of(&l);
        assert!(
            got.iter()
                .any(|(x, s)| x == t && s.starts_with(&format!("{host} ")) && s.contains(".sql")),
            "{t:?} as SQL in {got:#?}"
        );
    };
    sql("DELETE", DQ);
    sql("SELECT", "string.quoted.other");
    sql("ORDER BY", "string.quoted.other");
    has(&l, r#"\""#, &format!("{DQ} constant.character.escape"));
    has(&l, "{s}", &format!("{DQ} constant.other.placeholder"));
    has(&l, "\"ls SELECT\"", DQ);
}

/// An opener alone at a line's end, and the lines after it (the guide's mistake 33).
#[test]
fn openers_at_a_lines_end() {
    for t in [
        "\"",
        "'",
        "\\",
        "\\\\",
        "\"\\",
        "'\\",
        "\"\\u{",
        "\"\\x",
        "@",
        "@\"",
        "@\"\\",
        ".",
        ".@",
        ".@\"",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "0x",
        "0",
        "1.",
        "1e",
        "fn",
        "const",
        "error",
        "error.",
        "break :",
        "x:",
        "a.b.",
        "print(\"{",
        "print(\"}",
        "print(\\\\{",
        "db.exec(\"",
        "db.exec(\"SELECT '",
        "db.exec(\\\\SELECT '",
        "/",
        "#",
        "é",
        "`",
    ] {
        lines(&format!("{t}\nx = 1;\n{t}\n{t}"));
    }
}

/// Every frame kind past the levels the state keeps, then closed.
#[test]
fn deep_frames() {
    let open = [
        "(", "[", "{", "fn f(", "a: Foo(", "print(", "db.exec(", "x = .{", "if (", "enum {",
        "error{", "struct {",
    ];
    let mut text = String::new();
    for i in 0..300 {
        text.push_str(open[i % open.len()]);
        text.push_str("\n\\\\SELECT {s} '\n");
    }
    for _ in 0..300 {
        text.push_str("} ) ]\n");
    }
    lines(&text);
}

/// A block lexes as its lines do one at a time, past every field's cap.
#[test]
fn a_block_lexes_as_its_lines() {
    let mut text =
        String::from("const\na\n: std\n.mem.A =\nerror\n.Foo;\nfn\nf\n(\nx\n: u8)\nvoid\n{\n");
    let open = [
        "x: Foo(\n",
        "fn f(a: [\n",
        "= .{\n",
        "enum {\n",
        "db.exec(\n",
        "print(\n",
        "error{\n",
        "while (\n",
        "{\n",
    ];
    for i in 0..60 {
        text.push_str(open[i % open.len()]);
        text.push_str("\\\\select 'a {d}\n\\\\b' -- c\n, .x, y\n:\n");
    }
    for _ in 0..60 {
        text.push_str("T\n)\nU\n]\nV }\n");
    }
    text.push_str("break\n:\nx;\nstruct\n{\na: u8 }\n");
    let one = lines(&text);
    let mut state = State::default();
    let mut all = Vec::new();
    let mut v = Vec::new();
    block(&mut state, &mut v, &mut |c| {
        for l in text.lines() {
            all.push(c.next(l.as_bytes()).to_vec());
        }
        None
    });
    assert_eq!(all, one.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>());
    assert_eq!(state, one.last().unwrap().1);
    assert!(one.iter().any(|(_, s)| s.depth > LEVELS));
    for prev in [P_DECL, P_NAMED, P_FN, P_FN_NAME, P_BREAK, P_LABEL] {
        assert!(
            one.iter().any(|(_, s)| s.arg & 0xf == u16::from(prev)),
            "a line ends after {prev}"
        );
    }
    assert!(one.iter().any(|(_, s)| s.withs[2] != 0), "SQL's context");
}

/// Each construct repeated on one long line lexes in linear time (the guide's mistake 17).
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "a, ",
        "f(a, ",
        "a.b.",
        "x: a.b(",
        "A.b(",
        "const A = ",
        "const A = std.",
        "a: ",
        "a :",
        "{",
        "}",
        "({[",
        ")",
        "print(\"{",
        "\"{a\\\"",
        "\"{\", ",
        "@\"",
        "@\"a\\\"",
        "error ",
        "db.exec(\"SELECT ",
        "db.exec(\"SELECT '\", ",
        "'\\u{",
        "extern packed ",
        "async ",
        ".a ",
        "1.1",
        "0x1p-",
        "{{",
        "{aaaa",
        "\\\\{",
    ] {
        let line = unit.repeat(20_000);
        let t = std::time::Instant::now();
        let _ = of(&[&line]);
        assert!(t.elapsed().as_secs() < 2, "{unit:?}: {:?}", t.elapsed());
    }
}
