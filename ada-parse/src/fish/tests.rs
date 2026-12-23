//! Fish's scanner's tests (X-210): its readings, each departure from bat's grammar among them, the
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
                s.start as usize >= at && s.end > s.start && s.end as usize <= l.len(),
                "{l:?}: {spans:?}"
            );
            assert!(
                l.is_char_boundary(s.start as usize) && l.is_char_boundary(s.end as usize),
                "{l:?}: a character split, {spans:?}"
            );
            at = s.end as usize;
        }
        out.push((spans, state));
    }
    out
}

/// The tokens' texts and scopes, `.fish` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Fish, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".fish", "")))
        .collect()
}

/// Every `text` in `lines` is of `scopes`, and there is one.
#[track_caller]
fn has(lines: &[&str], text: &str, scopes: &str) {
    let got = of(lines);
    assert!(
        got.iter().any(|(t, s)| t == text && s == scopes),
        "{text:?} as {scopes:?} in {got:#?}"
    );
    assert!(
        got.iter().all(|(t, s)| t != text || s == scopes),
        "every {text:?} as {scopes:?} in {got:#?}"
    );
}

/// `text` in `lines` has no token.
#[track_caller]
fn plain(lines: &[&str], text: &str) {
    let got = of(lines);
    assert!(
        got.iter().all(|(t, _)| t != text),
        "{text:?} plain in {got:#?}"
    );
}

const COMMAND: &str = "variable.function";
const KEYWORD: &str = "keyword.control.conditional";
const OPTION: &str = "variable.parameter";
const VAR: &str = "variable.other";
const DQ: &str = "string.quoted.double";
const SQ: &str = "string.quoted.single";

#[test]
fn commands_and_keywords() {
    let t = &[
        "if test -n $x; and not false",
        "    echo yes | grep y && cat || true",
        "else if ! true",
        "    command ls; builtin set x 1; exec bash",
        "else",
        "    time sleep 1",
        "end",
        "while true; break; end",
        "begin; continue; end | sort",
        "switch $x",
        "    case a b",
        "        return 1",
        "end",
    ];
    for w in [
        "if", "else", "end", "while", "begin", "switch", "case", "return", "break", "continue",
    ] {
        has(t, w, KEYWORD);
    }
    for w in [
        "test", "echo", "grep", "cat", "true", "false", "ls", "set", "bash", "sleep", "sort",
    ] {
        has(t, w, COMMAND);
    }
    has(t, "and", "keyword.operator.word");
    has(t, "not", "keyword.operator.word.not");
    has(t, "!", "keyword.operator.word.bang");
    for w in ["command", "builtin", "exec", "time"] {
        has(t, w, "support.function");
    }
    has(t, "|", "keyword.operator.pipe");
    has(t, "&&", "keyword.operator.control");
    has(t, "||", "keyword.operator.control");
    // arguments are plain, a keyword's word too
    plain(t, "yes");
    plain(&["echo if end function"], "end");
    plain(&["echo if end function"], "if");
}

/// Where fish's parser takes a keyword for a command of its name.
#[test]
fn keywords_as_commands() {
    let t = &["command -v foo", "builtin -n"];
    has(t, "command", COMMAND);
    has(t, "builtin", COMMAND);
    has(t, "v", OPTION);
    for (t, w) in [
        ("begin --help; end", "begin"),
        ("if -h", "if"),
        ("and --help", "and"),
        ("not -q", "not"),
        ("while ; true ; end", "while"),
        ("echo (function)", "function"),
        ("switch", "switch"),
    ] {
        has(&[t], w, COMMAND);
    }
    // a block's `begin` alone, and other options, keep the keyword
    has(&["begin", "end"], "begin", KEYWORD);
    has(&["if -q x; end"], "if", KEYWORD);
}

#[test]
fn functions_and_loops() {
    let t = &[
        "function fish_prompt --description 'the prompt' -a x",
        "    for f in a b (ls)",
        "        echo $f",
        "    end",
        "end",
    ];
    has(t, "function", KEYWORD);
    has(t, "fish_prompt", "entity.name.function");
    has(
        t,
        "--",
        "variable.parameter punctuation.definition.option.long.begin",
    );
    has(t, "description", OPTION);
    has(
        t,
        "-",
        "variable.parameter punctuation.definition.option.short",
    );
    has(t, "for", KEYWORD);
    has(t, "in", KEYWORD);
    plain(&["for f in a"], "f");
    has(t, "ls", COMMAND);
    plain(&["for in in a"], "in in");
}

#[test]
fn options() {
    let t = &["ls -la --color=auto", "git commit -m 'x' -"];
    has(t, "la", OPTION);
    has(t, "color", OPTION);
    has(
        t,
        "=",
        "variable.parameter punctuation.definition.option.long.separator",
    );
    // a long option's value is an argument's
    plain(t, "auto");
    has(&["a --width=80"], "80", "constant.numeric");
    // `case`'s patterns are no options
    plain(&["switch $x; case --all -a"], "all");
    // a line continued after `|` or `and` keeps the command's place
    has(&["a | \\", "    string x"], "string", COMMAND);
    has(&["true; and \\", "    echo x"], "echo", COMMAND);
    has(t, "m", OPTION);
    let t = &["ls -- -x --y"];
    has(
        t,
        "--",
        "variable.parameter punctuation.definition.option.end",
    );
    plain(t, "-x");
    plain(t, "--y");
    // a lone `-` is stdin's name
    assert!(of(&["cat -"]).iter().all(|(t, _)| t != "-"));
    // a new statement has options again
    has(&["a -- -x; b -y"], "y", OPTION);
}

#[test]
fn strings_and_escapes() {
    let t = &[r#"echo "a $x b" 'c\'d\\e\n' "f\"g\$h\\i\nj""#];
    has(t, "a ", DQ);
    has(t, "x", VAR);
    has(t, r"\'", "string.quoted.single constant.character.escape");
    has(t, r#"\""#, "string.quoted.double constant.character.escape");
    has(t, r"\$", "string.quoted.double constant.character.escape");
    has(t, "e\\n", SQ);
    has(t, "i\\nj", DQ);
    let t = &[r"echo a\nb \x41 \u00e9 \$x \  \033"];
    for e in [r"\n", r"\x41", r"\u00e9", r"\$", r"\ ", r"\033"] {
        has(t, e, "constant.character.escape");
    }
}

#[test]
fn variables_and_slices() {
    let t = &[
        "echo $argv[1..-1] $$name \"$x[2] $y[$i]\"",
        "echo $x[(count $x)]",
    ];
    has(t, "argv", VAR);
    has(t, "name", VAR);
    has(t, "1", "constant.numeric");
    has(t, "..", "keyword.operator.range");
    has(t, "-1", "constant.numeric");
    has(t, "2", "constant.numeric");
    has(t, "[", "punctuation.section.brackets.begin");
    has(t, "count", COMMAND);
}

#[test]
fn substitutions() {
    let t = &[
        "set x (dirname (status filename))/x",
        "echo $(date) \"a $(pwd) b\" c(echo d)e",
    ];
    has(t, "dirname", COMMAND);
    has(t, "status", COMMAND);
    has(t, "date", COMMAND);
    has(t, "pwd", COMMAND);
    has(t, "echo", COMMAND);
    has(t, " b", DQ);
    has(t, "(", "punctuation.section.parens.begin");
    has(t, ")", "punctuation.section.parens.end");
    has(t, "$", "punctuation.definition.variable");
    plain(t, "/x");
    // a slice of a substitution's output
    let t = &["set cmd (commandline -opc)[2..-1]"];
    has(t, "2", "constant.numeric");
    has(t, "..", "keyword.operator.range");
    has(t, "]", "punctuation.section.brackets.end");
    // an assignment's substitution: the command after it
    for t in [
        "FOO=(x) cmd arg",
        "FOO=$(x)y cmd arg",
        "FOO=\"$(x) y\" cmd arg",
        "FOO=(x) exec cmd",
    ] {
        has(&[t], "cmd", COMMAND);
        plain(&[t], "arg");
    }
}

#[test]
fn redirections_and_pipes() {
    let t = &[
        "make 2>&1 &| less",
        "cmd >>out 2>/dev/null <in >&2 2>>err >?f &>all",
        "a 2>| b; c &",
    ];
    has(t, "2", "constant.numeric.file-descriptor");
    has(&["make 2>&1"], "&", "keyword.operator.redirect.dereference");
    has(&["a &"], "&", "keyword.operator.control");
    has(t, "&|", "keyword.operator.pipe");
    has(t, ">>", "keyword.operator.redirect.write.append");
    has(t, "<", "keyword.operator.redirect.read");
    has(t, "?", "keyword.operator.redirect.clobber-test");
    has(t, "&>", "keyword.operator.redirect.write.truncate");
    has(t, ">|", "keyword.operator.pipe");
    has(t, "less", COMMAND);
    has(t, "b", COMMAND);
    plain(t, "out");
}

#[test]
fn words_with_operators() {
    let t = &[
        "echo {a,b}c ~/x *.txt **/y a#b #c",
        "echo a&b x=y; FOO=bar BAZ=$x cmd arg",
        "[ -f a ]; and test -d b",
        "echo 1 +2 3.5 0x1f 1e5 1a",
    ];
    has(t, "{", "punctuation.section.braces.begin");
    has(t, ",", "punctuation.section.braces.separator");
    has(t, "~", "keyword.operator.tilde");
    has(t, "*", "keyword.operator.single-star");
    has(t, "**", "keyword.operator.double-star");
    has(t, "#", "comment.line punctuation.definition.comment");
    has(t, "c", "comment.line");
    plain(t, "a#b");
    plain(t, "a&b");
    plain(t, "x=y");
    has(t, "FOO", "variable.parameter");
    has(t, "=", "keyword.operator.assignment");
    has(t, "cmd", COMMAND);
    has(t, "[", "support.function.test.begin");
    has(t, "]", "support.function.test.end");
    for n in ["1", "+2", "3.5", "0x1f", "1e5"] {
        has(t, n, "constant.numeric");
    }
    plain(t, "1a");
}

#[test]
fn blocks() {
    let t = &["{ echo a; echo b } > out"];
    has(t, "{", "punctuation.section.block.begin");
    has(t, "}", "punctuation.section.block.end");
    has(t, "echo", COMMAND);
}

#[test]
fn across_lines() {
    let t = &[
        "set -l x 'one",
        "two' \"three",
        "$four $(five",
        "six) seven\" eight \\",
        "    nine",
        "echo {a,",
        "b} (ten",
        "    eleven)",
        "twelve",
    ];
    has(t, "two", SQ);
    has(t, "four", VAR);
    has(t, "five", COMMAND);
    has(t, "six", COMMAND);
    has(t, " seven", DQ);
    plain(t, "eight");
    plain(t, "nine");
    has(t, "eleven", COMMAND);
    has(t, "twelve", COMMAND);
    has(t, "\\", "constant.character.escape.newline");
    let l = lines(&t.join("\n"));
    assert_eq!(l.last().unwrap().1, State::default());
    // a comment line in a continued statement goes on with it; an empty one ends it
    let t = &[
        "fzf --multi \\",
        "    # a header",
        "    --header-lines=1 \\",
        "",
        "next",
    ];
    has(t, "header-lines", OPTION);
    has(t, "next", COMMAND);
}

#[test]
fn regexes_in_string_match_and_replace() {
    let t = &[
        r"string match -r '^(\d+)\.x$' $v",
        r#"string replace -ra "a\"b+" 'c' -- $v"#,
        r"string match -q --regex -- '[a-z]*' x",
        r"set m (string match -r 'it\'s?' $v)",
    ];
    let got = of(t);
    let re = |text: &str| got.iter().any(|(t, s)| t == text && s.contains(".regexp"));
    assert!(re("\\d"), "{got:#?}");
    assert!(re("+"), "{got:#?}");
    assert!(re("[") && re("*"), "{got:#?}");
    assert!(re("?"), "{got:#?}");
    has(t, r"\'", "string.quoted.single constant.character.escape");
    has(t, r#"\""#, "string.quoted.double constant.character.escape");
    // the replacement, and patterns without `-r`, a `$` or another command, are strings
    for t in [
        r"string replace -r 'a' 'b+' $v",
        r"string match 'a+' $v",
        r#"string match -r "a$x+" $v"#,
        r"string split -r 'a+' $v",
        r"echo -r 'a+'",
    ] {
        let got = of(&[t]);
        assert!(
            got.iter()
                .all(|(text, s)| !(text.contains('+') && s.contains("regexp"))),
            "{t}: {got:#?}"
        );
    }
}

#[test]
fn chained_slices_and_loop_values() {
    let t = &["echo $x[1][3] \"$$y[2][4]\"", "for o in -i --in; end"];
    for n in ["1", "2", "3", "4"] {
        has(t, n, "constant.numeric");
    }
    plain(t, "-i");
    plain(t, "--in");
}

/// An opener alone at a line's end, and a lone character that starts a token.
#[test]
fn openers_at_a_lines_end() {
    for s in [
        "'", "\"", "\\", "'\\", "\"\\", "#", "$", "$$", "$(", "\"$(", "\"$", "(", ")", "{", "}",
        "[", "]", "$x[", "\"$x[", "-", "--", "--a=", "&", "|", ">", "2>", ">&", "2>&", "&>", "*",
        "~", "a=", "for", "for x", "function", "[ a", "\"\\", "'a\\", "\\c", "\\cé", "\\x", "\\u",
        "\\U", "\\0", "\\é",
    ] {
        lines(&format!("{s}\n{s} x\n{s}"));
    }
}

/// A block lexes as its lines do one at a time, with every frame and mode past what a line keeps.
#[test]
fn a_block_lexes_as_its_lines() {
    let deep = "echo ((((((((((((((((((((a {b,$c[(d \"$(e".to_owned();
    let text = [
        "function f -d 'x",
        "y' -a b",
        "    for x in (seq 3",
        "        )",
        deep.as_str(),
        "\")}])))))))))))))))))))",
        "    [ (echo -n x \\",
        "      -y) ] && echo \"a",
        "b$c[1]\" { d,",
        "e }",
        "end",
    ]
    .join("\n");
    let one: Vec<_> = lines(&text);
    let mut state = State::default();
    let mut spans = Vec::new();
    let mut i = 0;
    let ls: Vec<&str> = text.lines().collect();
    block(&mut state, &mut spans, &mut |c| {
        for (k, l) in ls.iter().enumerate() {
            let got = c.next(l.as_bytes()).to_vec();
            assert_eq!(got, one[k].0, "line {k}: {l:?}");
            i += 1;
        }
        None
    });
    assert_eq!(i, ls.len());
    assert_eq!(state, one.last().unwrap().1);
}

/// Long lines of each construct lex in linear time.
#[test]
#[cfg_attr(miri, ignore)]
fn long_lines_are_linear() {
    for unit in [
        "a ",
        "echo -x --y=z 'a' \"b $c\" ",
        "$a[1..2]",
        "$",
        "(",
        "$(",
        "\"$(",
        ")",
        "{",
        "}",
        "{a,",
        "[ ",
        "\\",
        "'\\",
        "\"\\",
        "# ",
        "-",
        "2>&1 ",
        "&",
        "a=",
        "if ",
        "command ",
        "$x[",
    ] {
        let short = unit.repeat(4_000);
        let long = unit.repeat(16_000);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let run = |s: &str, spans: &mut Vec<crate::Span>| {
            let mut state = State::default();
            spans.clear();
            line(s.as_bytes(), &mut state, &mut Out::new(spans));
        };
        crate::tests::assert_linear(unit, || run(&short, &mut a), || run(&long, &mut b));
    }
}
