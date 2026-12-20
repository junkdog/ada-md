//! Batch File's scanner's tests (X-211): its readings, each departure from bat's grammar among
//! them, the state across lines, a block against its lines, linear time on long lines.

use super::*;
use crate::Lang;
use crate::tests::marked;

/// Each line of `text` lexed alone from the state the one before left: its spans (checked in
/// order, on the line, on whole characters) and the state after it.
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

/// The tokens' texts and scopes, `.dosbatch` left off each scope.
fn of(lines: &[&str]) -> Vec<(String, String)> {
    marked(Lang::Batch, lines)
        .into_iter()
        .map(|(t, s)| (t.to_owned(), s.replace(".dosbatch", "")))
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

const COMMAND: &str = "keyword.command";
const STATEMENT: &str = "keyword.control.statement";
const CONDITIONAL: &str = "keyword.control.conditional";
const REPEAT: &str = "keyword.control.repeat";
const VAR: &str = "variable.other.readwrite";
const PARAM: &str = "variable.parameter";
const PARAM_MARK: &str = "variable.parameter punctuation.definition.variable";
const FUNCTION: &str = "meta.function-call variable.function";
const DQ: &str = "string.quoted.double";
const UNQUOTED: &str = "string.unquoted";
const NUMBER: &str = "constant.numeric.integer.decimal";
const ESCAPE: &str = "constant.character.escape";

#[test]
fn commands_where_a_command_stands() {
    let t = &[
        "@echo off",
        "cd /d %~dp0 & copy a b && del c || type d | find \"x\"",
        "xcopy /y path\\copy dir",
        "python setup.py install",
    ];
    has(t, "echo", COMMAND);
    has(t, "@", "keyword.operator.at");
    has(t, "cd", COMMAND);
    has(t, "copy", COMMAND);
    has(t, "del", COMMAND);
    has(t, "type", COMMAND);
    has(t, "find", COMMAND);
    has(t, "xcopy", COMMAND);
    // an argument spelled like a command is an argument
    plain(t, "dir");
    plain(t, "python");
    plain(t, "install");
    has(t, "&", "keyword.operator.conditional");
    has(t, "&&", "keyword.operator.conditional");
    has(t, "||", "keyword.operator.conditional");
    has(t, "|", "keyword.operator.pipe");
    // ASCII case folded, a name's end at a byte past its word (`echo.`, `cmd.exe`)
    has(&["ECHO.", "Echo hi"], "ECHO", COMMAND);
    has(&["cmd.exe /c x"], "cmd", COMMAND);
    plain(&["cmd.exe /c x"], ".exe");
    plain(&["echoes x"], "echoes");
}

#[test]
fn comments_and_labels() {
    let t = &[
        "rem a (comment) & not a command",
        "REM",
        ":: a comment",
        ": a comment too",
        ":label  what cmd ignores",
        "echo x & :: a comment after a command",
        "echo : not a comment",
    ];
    has(t, "rem", "keyword.command.rem");
    has(t, "REM", "keyword.command.rem");
    has(t, " a (comment) & not a command", "comment.line.rem");
    has(t, "::", "comment.line.colon punctuation.definition.comment");
    has(t, ": ", "comment.line.colon punctuation.definition.comment");
    has(t, "label", "entity.name.label");
    has(t, "  what cmd ignores", "comment.line.colon");
    has(t, " a comment after a command", "comment.line.colon");
    plain(t, ": not a comment");
    // a `)` in a comment closes nothing
    let s = lines("(\nrem )\n)\n");
    assert_eq!(s[1].1.word(), 1);
    assert_eq!(s[2].1.word(), 0);
}

#[test]
fn variables_by_phase() {
    let t = &[
        "echo %PATH% %~dp0 %1 %* !delayed! %%",
        "echo %str:~0,-2% !s:a=b! %errorlevel% %CD%",
        "echo 100% done",
        "echo !a:%bb%=c!",
    ];
    has(t, "PATH", VAR);
    has(t, "~dp0", PARAM);
    has(t, "1", PARAM);
    has(t, "*", PARAM);
    has(t, "delayed", VAR);
    has(t, "%%", ESCAPE);
    has(t, ":~", "variable.other.readwrite punctuation.separator");
    has(t, "-2", "variable.other.readwrite constant.numeric");
    has(t, "c", "variable.other.readwrite string.unquoted");
    has(t, "errorlevel", "variable.language");
    has(t, "CD", "variable.language");
    // a `%` alone is dropped by cmd: plain
    let g = of(&["echo 100% done"]);
    assert!(g.iter().all(|(_, s)| !s.starts_with("variable")), "{g:#?}");
    // a delayed variable's substitution holds a `%…%` one
    has(t, "bb", VAR);
    // `%…%` runs to the next `%` whatever stands between (phase 1)
    has(&["echo %a & b%"], "a & b", VAR);
}

#[test]
fn for_loops() {
    let t = &[
        "for /f \"tokens=1,2 delims=,\" %%a in ('dir /b ^| find \"x\"') do (",
        "  echo %%a %%~nxb",
        ")",
        "for %%i in (a,b",
        "  c) do echo %%i",
        "echo %%a",
    ];
    has(t, "for", REPEAT);
    has(t, "in", REPEAT);
    has(t, "do", REPEAT);
    has(t, "tokens=1,2 delims=,", DQ);
    has(t, "^|", ESCAPE);
    has(t, "~nxb", PARAM);
    has(t, "i", PARAM);
    has(t, ",", "punctuation.separator");
    // outside a loop's body, `%%` is an escaped `%`
    let got = of(t);
    assert_eq!(
        got.iter().filter(|(t, s)| t == "%%" && s == ESCAPE).count(),
        1,
        "{got:#?}"
    );
    assert_eq!(
        got.iter().filter(|(_, s)| s == PARAM_MARK).count(),
        5,
        "{got:#?}"
    );
    // the set over lines, its items no commands
    plain(&["for %%f in (", "  copy", ") do echo"], "copy");
    // `for /f`'s `('…')` is a command line, its escaped operators its own
    let t = &[
        "for /f %%a in ('dir /b ^| findstr x 2^>nul') do echo",
        "for /f \"usebackq\" %%a in (`type f`) do echo",
    ];
    has(t, "dir", COMMAND);
    has(t, "findstr", COMMAND);
    has(t, "type", COMMAND);
    has(t, "nul", "constant.language");
    // `/r`'s path a variable, the loop's variable after it
    let t = &["for /r %root% %%f in (*.txt) do echo"];
    has(t, "root", VAR);
    has(t, "f", PARAM);
}

#[test]
fn if_and_else() {
    let t = &[
        "if /i not \"%1\"==\"\" (",
        "  if exist build\\x.txt del build\\x.txt",
        ") else if %x% EQU 0 (echo zero) else echo other",
        "if defined FOO if errorlevel 1 goto fail",
        "if \"a\" == \"b\" copy x y",
    ];
    has(t, "if", CONDITIONAL);
    has(t, "else", CONDITIONAL);
    has(t, "not", "keyword.operator.logical");
    has(t, "exist", "keyword.other");
    has(t, "defined", "keyword.other");
    has(t, "errorlevel", "keyword.other");
    has(t, "==", "keyword.operator.comparison");
    has(t, "EQU", "keyword.operator.comparison");
    has(t, "0", NUMBER);
    has(t, "del", COMMAND);
    has(t, "copy", COMMAND);
    has(t, "goto", STATEMENT);
    has(t, "fail", FUNCTION);
    // the commands after a condition
    has(t, "echo", COMMAND);
    // `else` is a word where no block's `)` stands before it
    plain(&["echo a else b"], "else");
}

#[test]
fn goto_and_call() {
    let t = &[
        "goto :eof",
        "goto end",
        "GOTO:EOF",
        "call :sub arg 1",
        "call build.bat x",
        "call set X=%%Y%%",
        "exit /b 2",
    ];
    has(t, "eof", "keyword.control.flow.return");
    has(t, "EOF", "keyword.control.flow.return");
    has(t, "end", FUNCTION);
    has(t, "sub", FUNCTION);
    has(t, "build.bat", FUNCTION);
    has(t, "set", COMMAND);
    has(t, "X", VAR);
    has(t, "exit", STATEMENT);
    has(t, "2", NUMBER);
    has(t, ":", "punctuation.separator");
    // `eof` without its `:` is a label's name
    has(&["goto eof"], "eof", FUNCTION);
}

#[test]
fn set_and_its_values() {
    let t = &[
        "set name=a value %x% \"quoted\" ^& more",
        "set \"q=v w\" ignored",
        "set /p answer=Your answer: ",
        "set /a n=(1+2)*0x10, m+=n %% 3",
        "set /a \"k=1<<4|2\"",
        "set LIST",
    ];
    has(t, "name", VAR);
    has(t, "=", "keyword.operator.assignment");
    has(t, "a value ", UNQUOTED);
    has(t, "x", VAR);
    has(t, "^&", ESCAPE);
    has(t, "q", VAR);
    has(t, "v w", DQ);
    plain(t, "ignored");
    has(t, "answer", VAR);
    has(t, "Your answer: ", UNQUOTED);
    has(t, "+=", "keyword.operator.assignment.augmented");
    has(t, "%%", "keyword.operator.arithmetic");
    has(
        t,
        "0x",
        "constant.numeric.integer.hexadecimal punctuation.definition.numeric.hexadecimal",
    );
    has(t, "<<", "keyword.operator.arithmetic");
    has(t, "LIST", VAR);
    // a value's `)` ends it in a block only
    has(&["set x=a)b"], "a)b", UNQUOTED);
    let g = of(&["(set x=a)", "echo"]);
    assert!(
        g.iter()
            .any(|(t, s)| t == ")" && s == "punctuation.section.group.end"),
        "{g:#?}"
    );
    // a value goes on past a `^` line's end
    has(&["set x=a^", "b"], "b", UNQUOTED);
}

#[test]
fn strings_numbers_redirections() {
    let t = &[
        "echo \"a ^ b & c\" > out.txt 2>&1",
        "ping -n 3 host >nul",
        "dir *.txt 1>>log 2>nul",
        "type nul > x",
    ];
    // `^` is a plain byte in quotes
    has(t, "a ^ b & c", DQ);
    // `^^!` leaves a `!` under delayed expansion: no variable starts there
    has(&["echo Done^^! Next!"], "^^!", ESCAPE);
    plain(&["echo Done^^! Next!"], " Next");
    // in quotes, phase 5 takes `^!` as a `!`
    has(&["del \"a^!b.exe\" \"c^!d\""], "a^!b.exe", DQ);
    has(t, ">", "keyword.operator.redirection");
    has(t, ">&", "keyword.operator.redirection");
    has(t, ">>", "keyword.operator.redirection");
    has(t, "3", NUMBER);
    has(t, "nul", "constant.language");
    let g = of(t);
    assert!(g.iter().any(|(t, s)| t == "2" && s == NUMBER), "{g:#?}");
    // a digit in a word is the word's
    plain(&["echo v8 x86"], "8");
}

#[test]
fn blocks_across_lines() {
    let s = lines("if 1==1 (\n  for %%a in (x) do (\n    echo %%a\n  )\n) else (\n  echo b\n)\n");
    assert_eq!(s[0].1.word(), F_BLOCK);
    assert_eq!(s[1].1.word(), F_BLOCK << FW | F_BODY);
    assert_eq!(s[3].1.word(), F_BLOCK);
    assert_eq!(s[4].1.word(), F_BLOCK);
    assert_eq!(s[6].1.word(), 0);
    // a `)` closes a block wherever it stands unquoted
    let g = of(&["(echo Some(more)Potatoes)"]);
    let ends: Vec<_> = g.iter().filter(|(t, _)| t == ")").collect();
    assert_eq!(ends.len(), 1, "{g:#?}");
}

#[test]
fn a_caret_joins_lines() {
    let t = &["echo a ^", "& b", "copy x ^", "  y"];
    has(t, "^", ESCAPE);
    // the joined line's first byte is a plain one
    plain(t, "&");
    plain(t, "y");
    let s = lines("echo a ^\nb\nc");
    assert_eq!(s[0].1.arg & 1 << 10, 1 << 10);
    assert_eq!(s[1].1.arg, 0);
}

#[test]
fn openers_at_a_lines_end() {
    for s in [
        "\"",
        "^",
        "%",
        "%%",
        "%~",
        "%~d",
        "%~$P",
        "!",
        "!a",
        "(",
        ")",
        "&",
        "|",
        ">",
        "2>",
        ">&",
        ":",
        "::",
        "rem",
        "if",
        "if not",
        "if a",
        "if a ==",
        "for",
        "for %%a",
        "for %%a in",
        "for %%a in (",
        "for %%a in (x)",
        "goto",
        "goto :",
        "call",
        "call :",
        "set",
        "set /a",
        "set /a \"",
        "set /a (",
        "set /p",
        "set \"",
        "set x=",
        "set x=^",
        "echo é^",
        "^é",
        "%%~",
        "%%~$x",
        "!a:~",
        "%a:~1,%",
        "%a:b=%",
    ] {
        lines(&format!("{s}\n{s} x\n{s}"));
        lines(&format!("for %%a in (x) do (\n{s}\n{s} x\n{s}"));
    }
}

/// A block lexes as its lines do one at a time, with every frame and mode past what a line keeps.
#[test]
fn a_block_lexes_as_its_lines() {
    let deep = "if a==b ".to_owned() + &"(".repeat(40) + "echo x";
    let text = [
        "@echo off",
        "for /f %%a in (",
        "  a,b",
        ") do (",
        deep.as_str(),
        &")".repeat(45),
        "set x=a ^",
        "b ^",
        "c",
        "set /a y=1+^",
        "2",
        "echo > ^",
        "out",
        "if exist x (echo a) else (",
        "echo %%a",
        ")",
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
        "echo %x% \"y\" ^& 1 ",
        "%",
        "!",
        "%a",
        "!a",
        "%~",
        "%%",
        "(",
        ")",
        "\"",
        "^",
        "set ",
        "set x=",
        "set \"",
        "set /a ",
        "if ",
        "for ",
        "goto ",
        "call ",
        ":",
        "2>",
        ">",
        "&",
        "=",
        ",",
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
