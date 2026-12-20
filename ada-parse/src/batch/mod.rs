//! Batch files (`.bat`, `.cmd`), one scanner of ada's own (X-211), from a floor probe (the same
//! file built with `ADA_PARSE_X211_SOL`): one loop over a line's bytes, a byte's action one load
//! from a table ([`ACT`]), what the next word is in a byte ([`Scan::want`]) and, where a word can
//! mean something, looked up once ([`WORDS`], ASCII case folded); frames only for `( … )`
//! ([`Scan::frames`], two bits a level): a block, a `for`'s body, a `for`'s set.
//!
//! The reading is `cmd.exe`'s, by its phases, not bat's grammar: a `%…%` expansion (phase 1)
//! runs to the next `%` on the line whatever stands between; `"` protects the special characters
//! `& | < > ( )` and `^` escapes one outside quotes (phase 2), a `^` at a line's end joining the
//! next; a command's word is a command only where a command stands (a line's start, after `&`,
//! `|`, `(`, `do`, an `if`'s condition…); `if`, `for`, `set`, `goto` and `call` read their own
//! syntax; a `)` closes a block wherever it stands unquoted, and nothing else nests; `rem` and a
//! `:` line take the rest of the line; `!…!` (phase 5) and a `for`'s `%%x` (phase 4) are
//! variables.

#[cfg(test)]
mod tests;

use crate::emit::{Rules, Run, Runs, Sink, Spans};
use crate::prim::{WORD, char_len, find_in};
use crate::words::{Words, text_len};
use crate::{Out, State};

/// The floor probe (X-211's `sol`): commands looked up where a command stands, strings,
/// variables whole, escapes, redirections, blocks, comments and labels; no `if`, `for`, `set`,
/// `goto` or `call` syntax, no number, no `nul`, no variable's modifiers, no `for` variable.
const SOL: bool = option_env!("ADA_PARSE_X211_SOL").is_some();

macro_rules! leaves {
    ($($name:ident = $scopes:literal,)*) => {
        crate::strs! {
            /// The leaves: a token's scopes.
            static LEAVES = ["", $($scopes),*]
        }
        leaves!(@ids 1u16; $($name)*);
    };
    (@ids $n:expr; $name:ident $($rest:ident)*) => {
        const $name: u16 = $n;
        leaves!(@ids $n + 1; $($rest)*);
    };
    (@ids $n:expr;) => {};
}

leaves! {
    REM = "keyword.command.rem.dosbatch",
    COMMENT_REM = "comment.line.rem.dosbatch",
    COMMENT_COLON = "comment.line.colon.dosbatch",
    COLON_MARK = "comment.line.colon.dosbatch punctuation.definition.comment.dosbatch",
    // a label's `:`, `goto`'s and `call`'s, a `for` set's `,`
    SEPARATOR = "punctuation.separator.dosbatch",
    LABEL = "entity.name.label.dosbatch",
    COMMAND = "keyword.command.dosbatch",
    // `goto`, `call`, `exit`
    STATEMENT = "keyword.control.statement.dosbatch",
    CONDITIONAL = "keyword.control.conditional.dosbatch",
    // `for`, its `in` and `do`
    REPEAT = "keyword.control.repeat.dosbatch",
    // `exist`, `defined`, `errorlevel`, `cmdextversion`
    OTHER = "keyword.other.dosbatch",
    RETURN = "keyword.control.flow.return.dosbatch",
    // what `goto` and `call` go to
    FUNCTION = "meta.function-call.dosbatch variable.function.dosbatch",
    AT = "keyword.operator.at.dosbatch",
    COMPARISON = "keyword.operator.comparison.dosbatch",
    LOGICAL = "keyword.operator.logical.dosbatch",
    // `&`, `&&`, `||`
    CONTROL = "keyword.operator.conditional.dosbatch",
    PIPE = "keyword.operator.pipe.dosbatch",
    REDIRECT = "keyword.operator.redirection.dosbatch",
    ASSIGN = "keyword.operator.assignment.dosbatch",
    AUGMENTED = "keyword.operator.assignment.augmented.dosbatch",
    ARITHMETIC = "keyword.operator.arithmetic.dosbatch",
    NUL = "constant.language.dosbatch",
    NUMBER = "constant.numeric.integer.decimal.dosbatch",
    HEX = "constant.numeric.integer.hexadecimal.dosbatch",
    HEX_MARK = "constant.numeric.integer.hexadecimal.dosbatch punctuation.definition.numeric.hexadecimal.dosbatch",
    OCTAL = "constant.numeric.integer.octal.dosbatch",
    OCTAL_MARK = "constant.numeric.integer.octal.dosbatch punctuation.definition.numeric.octal.dosbatch",
    ESCAPE = "constant.character.escape.dosbatch",
    DQ = "string.quoted.double.dosbatch",
    DQ_BEGIN = "string.quoted.double.dosbatch punctuation.definition.string.begin.dosbatch",
    DQ_END = "string.quoted.double.dosbatch punctuation.definition.string.end.dosbatch",
    // `set`'s value
    UNQUOTED = "string.unquoted.dosbatch",
    GROUP_BEGIN = "punctuation.section.group.begin.dosbatch",
    GROUP_END = "punctuation.section.group.end.dosbatch",
    VAR = "variable.other.readwrite.dosbatch",
    VAR_BEGIN = "variable.other.readwrite.dosbatch punctuation.definition.variable.begin.dosbatch",
    VAR_END = "variable.other.readwrite.dosbatch punctuation.definition.variable.end.dosbatch",
    // `:~`, `,`, `:` and `=` in a variable's modifier
    VAR_SEPARATOR = "variable.other.readwrite.dosbatch punctuation.separator.dosbatch",
    VAR_NUMBER = "variable.other.readwrite.dosbatch constant.numeric.dosbatch",
    VAR_STRING = "variable.other.readwrite.dosbatch string.unquoted.dosbatch",
    // cmd's dynamic variables, `%errorlevel%`, `%cd%`…
    LANG_VAR = "variable.language.dosbatch",
    LANG_BEGIN = "variable.language.dosbatch punctuation.definition.variable.begin.dosbatch",
    LANG_END = "variable.language.dosbatch punctuation.definition.variable.end.dosbatch",
    // `%1`, `%~dp0`, `%*`, a `for`'s `%%x`
    PARAM = "variable.parameter.dosbatch",
    PARAM_MARK = "variable.parameter.dosbatch punctuation.definition.variable.dosbatch",
}

/// The kinds a language's other scanners may embed Batch File with.
#[allow(dead_code)]
pub const KINDS: usize = LEAVES.len();

/// The scopes under the language's base a kind carries, outermost first.
pub fn scopes(kind: u16) -> Vec<&'static str> {
    LEAVES.get(usize::from(kind)).map_or_else(Vec::new, |l| {
        l.split(' ').filter(|s| !s.is_empty()).collect()
    })
}

// A byte's action ([`ACT`]). Below `A_SOFT`, an argument's plain byte; from `A_BLANK`, where a
// token ends.
const A_WORD: u8 = 0;
const A_DIGIT: u8 = 1;
/// A label or a comment where a command stands.
const A_COLON: u8 = 2;
/// Echo's off where a command stands.
const A_AT: u8 = 3;
/// A block where a command stands, a `for`'s set after its `in`.
const A_LPAREN: u8 = 4;
const A_SOFT: u8 = 5;
const A_PERCENT: u8 = 5;
const A_BANG: u8 = 6;
const A_QUOTE: u8 = 7;
const A_CARET: u8 = 8;
/// A block's end where one is open, else a plain byte.
const A_RPAREN: u8 = 9;
const A_BLANK: u8 = 10;
/// `,`, `;`, `=`: a token's end, `==` in an `if`.
const A_SEP: u8 = 11;
const A_AMP: u8 = 12;
const A_BAR: u8 = 13;
const A_LT: u8 = 14;
const A_GT: u8 = 15;

static ACT: [u8; 256] = {
    let mut t = [A_WORD; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b' ' | b'\t' | b'\r' | 0x0b | 0x0c => A_BLANK,
            b'0'..=b'9' => A_DIGIT,
            b':' => A_COLON,
            b'@' => A_AT,
            b'(' => A_LPAREN,
            b'%' => A_PERCENT,
            b'!' => A_BANG,
            b'"' => A_QUOTE,
            b'^' => A_CARET,
            b')' => A_RPAREN,
            b',' | b';' | b'=' => A_SEP,
            b'&' => A_AMP,
            b'|' => A_BAR,
            b'<' => A_LT,
            b'>' => A_GT,
            _ => A_WORD,
        };
        c += 1;
    }
    t
};

/// An argument's plain bytes but digits: [`ACT`] below `A_SOFT`, not `A_DIGIT`.
static PLAIN: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 256 {
        t[c] = ACT[c] < A_SOFT && ACT[c] != A_DIGIT;
        c += 1;
    }
    t
};

// The frames, two bits a level in [`Scan::frames`]; 0 past the 32 kept.
/// A block, `( … )` where a command stands.
const F_BLOCK: u64 = 1;
/// A `for`'s body, `do ( … )`: `%%x` is its variable.
const F_BODY: u64 = 2;
/// A `for`'s set, `in ( … )`.
const F_SET: u64 = 3;
const FW: u32 = 2;

// What the next word is ([`Scan::want`]).
/// A command's place: a line's start, after `&`, `|`, `(`, an `if`'s condition, `do`…
const W_CMD: u8 = 0;
/// An argument.
const W_ARG: u8 = 1;
/// `echo`'s text.
const W_ECHO: u8 = 2;
/// After `if` (and `not`, `/i`): a test's word or a comparison's first operand.
const W_IF: u8 = 3;
/// A comparison's operator.
const W_OP: u8 = 4;
/// A comparison's second operand: a command follows.
const W_RHS: u8 = 5;
/// A test's operand (`exist`'s path, `defined`'s name, `errorlevel`'s number): a command
/// follows.
const W_TEST: u8 = 6;
/// After `for`: its options and its variable.
const W_FOR: u8 = 7;
/// `in`, after a `for`'s variable.
const W_IN: u8 = 8;
/// The set's `(`, after `in`.
const W_SET_OPEN: u8 = 9;
/// A `for` set's item.
const W_ITEM: u8 = 10;
/// `do`, after a `for`'s set.
const W_DO: u8 = 11;
/// After a block's `)`: `else`.
const W_AFTER: u8 = 12;
/// `goto`'s label.
const W_GOTO: u8 = 13;
/// What `call` calls: a label or a command.
const W_CALL: u8 = 14;
/// After `set`: `/a`, `/p`, a name or a quoted assignment.
const W_SET: u8 = 15;
/// `set /p`'s name.
const W_SET_NAME: u8 = 16;
/// `set`'s value, to the command's end (over a `^` continuation too).
const W_SET_VALUE: u8 = 17;
/// `set /a`'s expression, to the command's end.
const W_ARITH: u8 = 18;
/// A redirection's target; [`Scan::resume`] after it.
const W_TARGET: u8 = 19;

// What a word is ([`WORDS`], [`INFO`]): its leaf in the low byte, the next `want` in the next,
// then where it is one.
const NEXT: u32 = 8;
/// Where a command stands.
const AT_CMD: u32 = 1 << 16;
/// After `if`: `not`, the tests.
const AT_IF: u32 = 1 << 17;
/// A comparison's operator.
const AT_OP: u32 = 1 << 18;
/// After a `for`'s variable.
const AT_IN: u32 = 1 << 19;
/// After a `for`'s set.
const AT_DO: u32 = 1 << 20;
/// After a block's `)`.
const AT_AFTER: u32 = 1 << 21;
/// `rem`: the rest of the line a comment.
const IS_REM: u32 = 1 << 22;
/// `do`: the statement's commands are a `for`'s body.
const IS_DO: u32 = 1 << 23;

const fn word(leaf: u16, next: u8, at: u32) -> u32 {
    leaf as u32 | (next as u32) << NEXT | at
}

/// The words with a reading, each with what it is: cmd's own syntax, then the commands bat's
/// grammar knows (cmd's internal commands and Windows' tools), colored where a command stands.
const SYNTAX_LIST: &[(&[u8], u32)] = &[
    (b"rem", word(REM, W_CMD, AT_CMD | IS_REM)),
    (b"echo", word(COMMAND, W_ECHO, AT_CMD)),
    (b"set", word(COMMAND, W_SET, AT_CMD)),
    (b"if", word(CONDITIONAL, W_IF, AT_CMD)),
    (b"else", word(CONDITIONAL, W_CMD, AT_CMD | AT_AFTER)),
    (b"for", word(REPEAT, W_FOR, AT_CMD)),
    (b"goto", word(STATEMENT, W_GOTO, AT_CMD)),
    (b"call", word(STATEMENT, W_CALL, AT_CMD)),
    (b"exit", word(STATEMENT, W_ARG, AT_CMD)),
    (b"not", word(LOGICAL, W_IF, AT_IF)),
    (b"exist", word(OTHER, W_TEST, AT_IF)),
    (b"defined", word(OTHER, W_TEST, AT_IF)),
    (b"errorlevel", word(OTHER, W_TEST, AT_IF)),
    (b"cmdextversion", word(OTHER, W_TEST, AT_IF)),
    (b"equ", word(COMPARISON, W_RHS, AT_OP)),
    (b"neq", word(COMPARISON, W_RHS, AT_OP)),
    (b"lss", word(COMPARISON, W_RHS, AT_OP)),
    (b"leq", word(COMPARISON, W_RHS, AT_OP)),
    (b"gtr", word(COMPARISON, W_RHS, AT_OP)),
    (b"geq", word(COMPARISON, W_RHS, AT_OP)),
    (b"in", word(REPEAT, W_SET_OPEN, AT_IN)),
    (b"do", word(REPEAT, W_CMD, AT_DO | IS_DO)),
];

/// The commands, as bat's grammar lists them (its few of two words left out).
#[rustfmt::skip]
const COMMAND_LIST: &[&[u8]] = &[
    b"aciniupd", b"adprep", b"append", b"arp", b"assoc", b"at", b"atmadm", b"attrib", b"autofail",
    b"backup", b"basica", b"bcdedit", b"bootcfg", b"break", b"cacls", b"cd", b"cdburn", b"certreq",
    b"certutil", b"change", b"chcp", b"chdir", b"chglogon", b"chgport", b"chgusr", b"chkdsk",
    b"chkntfs", b"choice", b"cipher", b"cleanmgr", b"clip", b"cls", b"cluadmin", b"cluster",
    b"cmd", b"cmdkey", b"cmstp", b"color", b"comp", b"compact", b"control", b"convert", b"copy",
    b"cprofile", b"cscript", b"csvde", b"ctty", b"date", b"dcgpofix", b"debug", b"defrag", b"del",
    b"deltree", b"devcon", b"dfscmd", b"dhcploc", b"diantz", b"dir", b"diskcomp", b"diskcopy",
    b"diskpart", b"doskey", b"dpath", b"driverquery", b"dsadd", b"dsget", b"dsmod", b"dsmove",
    b"dsquery", b"dsrm", b"dvdburn", b"edit", b"edlin", b"endlocal", b"epal", b"erase",
    b"eventcreate", b"eventtriggers", b"evntcmd", b"exe2bin", b"expand", b"explorer", b"extract",
    b"fastopen", b"fc", b"fdisk", b"filever", b"find", b"findramd", b"findstr", b"finger",
    b"flattemp", b"forcedos", b"forfiles", b"format", b"freedisk", b"fsutil", b"ftp", b"ftype",
    b"getmac", b"gettype", b"gpresult", b"gpupdate", b"graftabl", b"gwbasic", b"help", b"helpctr",
    b"hostname", b"icacls", b"iexpress", b"ifconfig", b"iisreset", b"inuse", b"ipconfig",
    b"ipxroute", b"irftp", b"jt", b"keyb", b"label", b"ldifde", b"lfnfor", b"lh", b"loadhigh",
    b"lock", b"lodctr", b"logman", b"logoff", b"lpq", b"lpr", b"macfile", b"makecab", b"md",
    b"mem", b"mkdir", b"mklink", b"mmc", b"mode", b"more", b"mountvol", b"move", b"mrinfo", b"msd",
    b"msg", b"msiexec", b"msinfo32", b"mstsc", b"mtrace", b"nbtstat", b"net", b"netdom", b"netsh",
    b"netstat", b"nlb", b"nlbmgr", b"nltest", b"notepad", b"nslookup", b"ntbackup",
    b"ntcmdprompt", b"ntdsutil", b"ntsd", b"ocsetup", b"odbcconf", b"openfiles", b"path",
    b"pathping", b"pause", b"pbadmin", b"pentnt", b"perfmon", b"ping", b"ping6", b"pkgmgr",
    b"popd", b"powercfg", b"print", b"prompt", b"pushd", b"qappsrv", b"qbasic", b"qchain",
    b"qfarm", b"qprocess", b"qserver", b"query", b"quser", b"qwinsta", b"rasdial", b"rasphone",
    b"rcp", b"rd", b"readline", b"recimg", b"recover", b"reg", b"regedit", b"regedt32", b"regini",
    b"register", b"regsvr32", b"relog", b"ren", b"rename", b"replace", b"reset", b"restore",
    b"rexec", b"risetup", b"rmdir", b"robocopy", b"route", b"rsh", b"rsm", b"rss", b"runas",
    b"rundll", b"rundll32", b"sc", b"schtasks", b"secedit", b"setlocal", b"setx", b"sfc",
    b"shadow", b"shift", b"shutdown", b"sort", b"start", b"subinacl", b"subst", b"sysocmgr",
    b"systeminfo", b"takeown", b"tapicfg", b"taskkill", b"tasklist", b"tcmsetup", b"tftp",
    b"time", b"timeout", b"title", b"tracerpt", b"tracert", b"tracert6", b"tracerte", b"tree",
    b"truename", b"tscon", b"tsdiscon", b"tsecimp", b"tskill", b"tsprof", b"tsshutdn", b"type",
    b"typeperf", b"tzchange", b"unlock", b"unlodctr", b"ver", b"verify", b"vhdmount", b"vol",
    b"vssadmin", b"w32tm", b"waitfor", b"where", b"whoami", b"winmsd", b"winmsdp", b"winnt",
    b"winnt32", b"winpop", b"winsat", b"wlbs", b"wmic", b"wscript", b"wupdmgr", b"xcacls",
    b"xcopy",
];

const NS: usize = SYNTAX_LIST.len();
const N: usize = NS + COMMAND_LIST.len();
static WORD_TEXT: [&[u8]; N] = {
    let mut t: [&[u8]; N] = [b""; N];
    let mut i = 0;
    while i < N {
        t[i] = if i < NS {
            SYNTAX_LIST[i].0
        } else {
            COMMAND_LIST[i - NS]
        };
        i += 1;
    }
    t
};
static WORDS: Words<1024, N, { text_len(&WORD_TEXT) }, true> = Words::new(&WORD_TEXT);
/// What a word is by its id; 0 for none.
static INFO: [u32; N + 1] = {
    let mut t = [0u32; N + 1];
    let mut i = 0;
    while i < N {
        t[i + 1] = if i < NS {
            SYNTAX_LIST[i].1
        } else {
            word(COMMAND, W_ARG, AT_CMD)
        };
        i += 1;
    }
    t
};

/// cmd's dynamic variables: `%errorlevel%`, `%cd%`, `%date%`…
const DYNAMIC_LIST: &[&[u8]] = &[
    b"errorlevel",
    b"cd",
    b"date",
    b"time",
    b"random",
    b"cmdextversion",
    b"cmdcmdline",
    b"highestnumanodenumber",
    b"__cd__",
    b"__appdir__",
];
static DYNAMIC: Words<32, { DYNAMIC_LIST.len() }, { text_len(DYNAMIC_LIST) }, true> =
    Words::new(DYNAMIC_LIST);

/// The modifiers of a parameter's or a `for` variable's `~`: `%~dpnx1`.
#[inline(always)]
fn modifier(c: u8) -> bool {
    matches!(
        c | 0x20,
        b'f' | b'd' | b'p' | b'n' | b'x' | b's' | b'a' | b't' | b'z'
    )
}

/// Whether `c` is a word's byte as bat's `\b` reads one: `[A-Za-z0-9_]`, or a byte of a character
/// past ASCII.
#[inline(always)]
fn wordy(c: u8) -> bool {
    WORD[usize::from(c)] || c >= 0x80
}

/// The byte at `p`, `\n` at the line's end.
#[inline(always)]
fn at(b: &[u8], p: usize) -> u8 {
    b.get(p).copied().unwrap_or(b'\n')
}

/// Where the run of ASCII word bytes from `p` ends: a command's name.
#[inline(always)]
fn word_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && WORD[usize::from(b[p])] {
        p += 1;
    }
    p
}

/// Where `bat`'s `\w` run from `p` ends.
#[inline(always)]
fn wordy_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && wordy(b[p]) {
        p += 1;
    }
    p
}

/// Where a token's plain bytes from `p` end (a variable, a string, an escape, a delimiter).
#[inline(always)]
fn plain_end(b: &[u8], mut p: usize) -> usize {
    while p < b.len() && ACT[usize::from(b[p])] < A_SOFT {
        p += 1;
    }
    p
}

/// Where a parameter's or a `for` variable's `~` modifiers from `s` end, and what stands after
/// them: `%~dp0`'s `0`, `%%~nxf`'s `f`. `None` if a `$name:` lacks its `:`.
#[inline]
fn modifiers_end(b: &[u8], s: usize) -> Option<usize> {
    let mut e = s;
    while modifier(at(b, e)) {
        e += 1;
    }
    if at(b, e) == b'$' {
        let c = find_in(b, e, b.len(), *b":");
        if c >= b.len() {
            return None;
        }
        e = c + 1;
    }
    Some(e)
}

/// Whether frames hold a `for`'s body.
#[inline(always)]
fn holds_body(f: u64) -> bool {
    const HI: u64 = 0xaaaa_aaaa_aaaa_aaaa;
    f & HI & !(f << 1) != 0
}

/// Lex `b`, a line of a batch file without its `\n`, from `state`.
#[inline(never)]
pub fn line(b: &[u8], state: &mut State, out: &mut Out) {
    line_on::<_, false>(b, state, out, Spans::new());
}

/// [`line()`]'s runs by theme rule pushed to `runs`.
#[inline(never)]
pub fn line_runs(
    b: &[u8],
    state: &mut State,
    out: &mut Out,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
) {
    let mut k = line_on::<_, true>(b, state, out, Runs::new(rules, runs));
    k.end_line(b.len());
}

#[inline(always)]
fn line_on<K: Sink, const SHARED: bool>(b: &[u8], state: &mut State, out: &mut Out, k: K) -> K {
    let mut s = Scan::new(b, out, k);
    s.load(state);
    s.k.open(s.out, b.len() / 4 + 16);
    s.lex_line::<SHARED>();
    s.k.close(s.out);
    *state = s.state();
    s.k
}

/// A block on one scan opened from `state` ([`crate::Carry`]).
pub fn block(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    pass: &mut dyn FnMut(&mut dyn crate::Carry) -> Option<usize>,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Spans::new());
    s.load(state);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = pass(&mut s);
    *state = s.state();
    rest
}

/// [`block`]'s runs by theme rule pushed to `runs` ([`crate::CarryRuns`]).
#[inline(never)]
pub fn block_runs(
    state: &mut State,
    spans: &mut Vec<crate::Span>,
    rules: &mut dyn Rules,
    runs: &mut Vec<Run>,
    lines: &mut crate::RunLines,
) -> Option<usize> {
    let mut out = Out::new(spans);
    let mut s = Scan::new(b"", &mut out, Runs::new(rules, runs));
    s.load(state);
    s.out.0.clear();
    s.k.open(s.out, 64);
    let rest = lines.pass(&mut s);
    *state = s.state();
    rest
}

impl crate::Carry for Scan<'_, '_, Spans> {
    fn next(&mut self, b: &[u8]) -> &[crate::Span] {
        // SAFETY: the line is set back to an empty one before `b`'s borrow ends
        self.carry::<false>(unsafe { crate::line_for(b) });
        self.out.0
    }
}

impl crate::CarryRuns for Scan<'_, '_, Runs<'_>> {
    fn next(&mut self, b: &[u8]) -> usize {
        // SAFETY: as above
        self.carry::<true>(unsafe { crate::line_for(b) });
        self.k.end_line(b.len())
    }
}

struct Scan<'b, 'c, K: Sink> {
    b: &'b [u8],
    /// What each open `(` opened ([`F_BLOCK`]…), two bits a level, the innermost lowest; past 32
    /// the outer ones are lost. No kind is 0, so no depth is kept.
    frames: u64,
    /// What the next word is ([`W_CMD`]…).
    want: u8,
    /// What a redirection's target goes back to.
    resume: u8,
    /// The line ends in a `^`, so its command goes on; kept, as the next line's
    /// [`Scan::was_continued`].
    continued: bool,
    /// The last line ended in a `^`: this one's first byte is a plain one.
    was_continued: bool,
    /// The statement's commands are a `for`'s body (after its `do`): `%%x` is its variable.
    body: bool,
    k: K,
    out: &'b mut Out<'c>,
}

impl<'b, 'c, K: Sink> Scan<'b, 'c, K> {
    #[inline(always)]
    fn new(b: &'b [u8], out: &'b mut Out<'c>, k: K) -> Self {
        Scan {
            b,
            frames: 0,
            want: W_CMD,
            resume: W_CMD,
            continued: false,
            was_continued: false,
            body: false,
            k,
            out,
        }
    }

    /// The scan's fields from `state`: the frames in its first eight levels, the small fields
    /// in [`State::arg`].
    #[inline(always)]
    fn load(&mut self, state: &State) {
        self.frames = state.word();
        let a = state.arg;
        self.want = (a & 31) as u8;
        self.resume = (a >> 5 & 31) as u8;
        self.continued = a & 1 << 10 != 0;
        self.body = a & 1 << 11 != 0;
    }

    /// The state the scan's last line left: every field as it is, so a block lexes as its lines
    /// do one at a time.
    #[inline(always)]
    fn state(&self) -> State {
        let mut s = State::default();
        s.set_word(self.frames);
        s.arg = u16::from(self.want)
            | u16::from(self.resume) << 5
            | u16::from(self.continued) << 10
            | u16::from(self.body) << 11;
        s
    }

    /// `b`, a block's next line, lexed on this scan, its sink closed; the scan's line an empty
    /// one again after.
    #[inline(always)]
    fn carry<const SHARED: bool>(&mut self, b: &'b [u8]) {
        self.k.start_line();
        self.b = b;
        self.lex_line::<SHARED>();
        self.k.close(self.out);
        self.b = b"";
    }

    /// A write: one call on the run sink.
    #[inline(always)]
    fn put(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge_call(&mut self.out, s, e, kind);
    }

    /// A write inlined, for the common tokens.
    #[inline(always)]
    fn put_hot(&mut self, s: usize, e: usize, kind: u16) {
        self.k.merge(&mut self.out, s, e, kind);
    }

    /// What opened the innermost frame, 0 for the script.
    #[inline(always)]
    fn top(&self) -> u64 {
        self.frames & 3
    }

    /// Whether `%%x` is a `for`'s variable here.
    #[inline(always)]
    fn in_for(&self) -> bool {
        self.body || holds_body(self.frames)
    }

    /// A command starts: after `&`, `|`.
    #[inline(always)]
    fn statement(&mut self) {
        self.want = W_CMD;
        self.resume = W_CMD;
    }

    /// The line; its code out of line where `SHARED` ([`Scan::code_shared`]).
    #[inline(always)]
    fn lex_line<const SHARED: bool>(&mut self) {
        self.was_continued = self.continued;
        self.continued = false;
        if SHARED {
            self.code_shared();
        } else {
            self.code();
        }
        // a line's end ends the statement, but after a `^`; a `for`'s set goes on with items
        if !self.continued {
            self.want = if self.top() == F_SET { W_ITEM } else { W_CMD };
            self.resume = W_CMD;
            self.body = false;
        }
    }

    /// The line's code out of line: on the run sink, one copy the line API and blocks share; on
    /// the span sink, which ada doesn't hold, inlined in the line API.
    #[inline(never)]
    fn code_shared(&mut self) {
        self.code();
    }

    /// The line's code.
    #[inline(always)]
    fn code(&mut self) {
        let b = self.b;
        let n = b.len();
        let mut p = 0;
        if self.was_continued && n > 0 {
            // the line joined to the last by its `^`: what that command was reading goes on, and
            // the first byte is a plain one (phase 2)
            p = match self.want {
                W_SET_VALUE if !SOL => self.set_value(0),
                W_ARITH if !SOL => self.arith(0),
                _ if matches!(b[0], b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'"' | b'^') => 1,
                _ => 0,
            };
        }
        while p < n {
            let c = b[p];
            let from = p;
            p = match ACT[usize::from(c)] {
                A_BLANK => {
                    let mut e = p + 1;
                    while e < n && ACT[usize::from(b[e])] == A_BLANK {
                        e += 1;
                    }
                    e
                }
                A_SEP => self.sep(p),
                A_AMP => {
                    let e = p + 1 + usize::from(at(b, p + 1) == b'&');
                    self.put_hot(p, e, CONTROL);
                    self.statement();
                    e
                }
                A_BAR => {
                    let double = at(b, p + 1) == b'|';
                    let e = p + 1 + usize::from(double);
                    self.put_hot(p, e, if double { CONTROL } else { PIPE });
                    self.statement();
                    e
                }
                A_LT | A_GT => self.redirect(p),
                A_LPAREN if self.want == W_CMD || self.want == W_SET_OPEN => self.open(p),
                A_RPAREN if self.frames != 0 => self.close(p),
                A_AT if self.want == W_CMD => {
                    self.put(p, p + 1, AT);
                    p + 1
                }
                A_COLON if self.want == W_CMD => self.colon(p),
                _ => self.token(p),
            };
            debug_assert!(p > from, "the code loop stood at {from}");
        }
    }

    /// `,`, `;` or `=` at `p`: an `if`'s `==`, a `for` set's separator, else a delimiter.
    #[inline(always)]
    fn sep(&mut self, p: usize) -> usize {
        if !SOL {
            let c = self.b[p];
            if c == b'=' && at(self.b, p + 1) == b'=' && self.want == W_OP {
                self.put(p, p + 2, COMPARISON);
                self.want = W_RHS;
                return p + 2;
            }
            if c != b'=' && self.want == W_ITEM {
                self.put(p, p + 1, SEPARATOR);
            }
        }
        p + 1
    }

    /// `(` at `p` where a command stands or a `for`'s set opens.
    #[inline(always)]
    fn open(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, GROUP_BEGIN);
        let kind = if SOL {
            F_BLOCK
        } else if self.want == W_SET_OPEN {
            F_SET
        } else if self.body {
            F_BODY
        } else {
            F_BLOCK
        };
        self.frames = self.frames << FW | kind;
        self.want = if kind == F_SET { W_ITEM } else { W_CMD };
        p + 1
    }

    /// `)` at `p`, a frame open: its end, wherever it stands unquoted (phase 2).
    #[inline(always)]
    fn close(&mut self, p: usize) -> usize {
        self.put_hot(p, p + 1, GROUP_END);
        let top = self.top();
        self.frames >>= FW;
        self.want = if SOL {
            W_ARG
        } else if top == F_SET {
            W_DO
        } else {
            W_AFTER
        };
        self.resume = W_CMD;
        p + 1
    }

    /// `<` or `>` at `p`: `<`, `>`, `>>`, `<&`, `>&` and the handle after them, or the target
    /// the next word is.
    #[inline(never)]
    fn redirect(&mut self, p: usize) -> usize {
        let b = self.b;
        let mut e = p + 1;
        if b[p] == b'>' && at(b, e) == b'>' {
            e += 1;
        }
        let amp = at(b, e) == b'&';
        e += usize::from(amp);
        self.put(p, e, REDIRECT);
        if amp {
            if !SOL && at(b, e).is_ascii_digit() {
                return match self.number(e) {
                    Ok(f) | Err(f) => f,
                };
            }
            return e;
        }
        if self.want != W_TARGET {
            self.resume = self.want;
        }
        self.want = W_TARGET;
        e
    }

    /// `:` at `p` where a command stands: a comment (`::`, `: `, `:+`…) or a label, and its line.
    #[inline(never)]
    fn colon(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        match at(b, p + 1) {
            b'\n' => {}
            b'+' | b'=' | b',' | b';' | b':' | b' ' | b'\t' | b'\r' => {
                self.put(p, p + 2, COLON_MARK);
                if n > p + 2 {
                    self.put(p + 2, n, COMMENT_COLON);
                }
            }
            _ => {
                self.put(p, p + 1, SEPARATOR);
                if SOL {
                    self.put(p + 1, n, LABEL);
                    return n;
                }
                // the label's name to a delimiter; what follows, cmd ignores
                let mut e = p + 1;
                while e < n && !matches!(b[e], b' ' | b'\t' | b'\r' | b'+' | b',' | b';' | b'=') {
                    e += 1;
                }
                self.put(p + 1, e, LABEL);
                if e < n {
                    self.put(e, n, COMMENT_COLON);
                }
            }
        }
        n
    }

    /// A token at `p`, by what stands there.
    #[inline(always)]
    fn token(&mut self, p: usize) -> usize {
        match self.want {
            W_CMD => self.command(p),
            W_ARG | W_ECHO => self.arg(p, !SOL),
            _ => self.token_rare(p),
        }
    }

    /// [`Scan::token`] for the places a statement's syntax gives.
    #[inline(never)]
    fn token_rare(&mut self, p: usize) -> usize {
        let b = self.b;
        match self.want {
            W_TARGET => {
                self.want = self.resume;
                if let Some(e) = self.nul(p) {
                    return e;
                }
                self.arg(p, !SOL)
            }
            W_TEST | W_RHS => {
                self.want = W_CMD;
                self.arg(p, true)
            }
            // `for /f`'s `('…')` (`` (`…`) `` with `usebackq`): a command line cmd runs
            W_ITEM if !SOL && matches!(b[p], b'\'' | b'`') => {
                self.want = W_CMD;
                p + 1
            }
            W_ITEM => self.arg(p, true),
            W_IF => {
                let e = word_end(b, p);
                if let Some(w) = self.lookup(p, e, AT_IF) {
                    self.put(p, e, (w & 0xff) as u16);
                    self.want = (w >> NEXT) as u8;
                    return e;
                }
                if b[p] == b'/' {
                    // `/i`
                    return self.arg(p, false);
                }
                self.want = W_OP;
                self.arg(p, true)
            }
            W_OP | W_IN | W_DO | W_AFTER => {
                let at = match self.want {
                    W_OP => AT_OP,
                    W_IN => AT_IN,
                    W_DO => AT_DO,
                    _ => AT_AFTER,
                };
                let e = word_end(b, p);
                if let Some(w) = self.lookup(p, e, at) {
                    self.put(p, e, (w & 0xff) as u16);
                    self.want = (w >> NEXT) as u8;
                    if w & IS_DO != 0 {
                        self.body = true;
                    }
                    return e;
                }
                self.want = W_ARG;
                self.arg(p, true)
            }
            W_FOR => self.for_word(p),
            W_GOTO => self.goto(p),
            W_CALL => self.call(p),
            W_SET => self.set(p),
            W_SET_NAME if b[p] == b'"' => self.quoted_assignment(p),
            W_SET_NAME => self.assignment(p),
            W_SET_VALUE => self.set_value(p),
            W_ARITH => self.arith(p),
            // W_SET_OPEN: no `(`
            _ => {
                self.want = W_ARG;
                self.arg(p, true)
            }
        }
    }

    /// What `b[s..e]` is where it can be one of `at`'s words.
    #[inline(always)]
    fn lookup(&self, s: usize, e: usize, at: u32) -> Option<u32> {
        if SOL || e == s || e - s > 13 || wordy(self::at(self.b, e)) {
            return None;
        }
        let w = WORDS.value(&self.b[s..e], &INFO);
        (w & at != 0).then_some(w)
    }

    /// A word where a command stands.
    #[inline(always)]
    fn command(&mut self, p: usize) -> usize {
        let b = self.b;
        let e = word_end(b, p);
        self.want = W_ARG;
        if e > p && e - p <= 13 && !wordy(at(b, e)) {
            let w = WORDS.value(&b[p..e], &INFO);
            if w & AT_CMD != 0 {
                if w & IS_REM != 0 {
                    self.put(p, e, REM);
                    if e < b.len() {
                        self.put(e, b.len(), COMMENT_REM);
                    }
                    return b.len();
                }
                self.put_hot(p, e, (w & 0xff) as u16);
                if !SOL {
                    self.want = (w >> NEXT) as u8;
                } else if w >> NEXT & 0xff == u32::from(W_ECHO) {
                    self.want = W_ECHO;
                }
                return e;
            }
            if !SOL && b[p].is_ascii_digit() && matches!(at(b, e), b'<' | b'>') {
                // a redirection's handle before the command: `2>nul cmd`
                self.put(p, e, NUMBER);
                self.want = W_CMD;
                return e;
            }
        }
        self.arg(p, false)
    }

    /// `nul` at `p` as a token of its own: the null device.
    #[inline(always)]
    fn nul(&mut self, p: usize) -> Option<usize> {
        let b = self.b;
        if SOL
            || b[p] | 0x20 != b'n'
            || at(b, p + 1) | 0x20 != b'u'
            || at(b, p + 2) | 0x20 != b'l'
            || wordy(at(b, p + 3))
        {
            return None;
        }
        self.put(p, p + 3, NUL);
        Some(p + 3)
    }

    /// An argument's token from `p` to a delimiter: its variables, strings, escapes and (where
    /// `nums`) numbers; its other bytes plain.
    #[inline(always)]
    fn arg(&mut self, mut p: usize, nums: bool) -> usize {
        let b = self.b;
        let n = b.len();
        if nums && let Some(e) = self.nul(p) {
            p = e;
        }
        while p < n {
            p = match ACT[usize::from(b[p])] {
                A_DIGIT if nums && (p == 0 || !wordy(b[p - 1])) => match self.number(p) {
                    Ok(e) | Err(e) => e,
                },
                a if a < A_SOFT => {
                    // to a digit (a number's place where no word byte stands before it)
                    let mut e = p + 1;
                    loop {
                        while e < n && PLAIN[usize::from(b[e])] {
                            e += 1;
                        }
                        if e < n && b[e].is_ascii_digit() && (!nums || wordy(b[e - 1])) {
                            // a word's digits
                            e += 1;
                            while e < n && b[e].is_ascii_digit() {
                                e += 1;
                            }
                            continue;
                        }
                        break e;
                    }
                }
                A_PERCENT => self.percent(p, n).unwrap_or(p + 1),
                A_BANG => self.bang(p, n).unwrap_or(p + 1),
                A_QUOTE => self.string(p),
                A_CARET => {
                    let e = self.caret(p);
                    if !SOL && self.top() == F_SET && self.escaped_operator(p) {
                        return e;
                    }
                    e
                }
                A_RPAREN if self.frames == 0 => p + 1,
                _ => return p,
            };
        }
        n
    }

    /// Whether the `^` at `p`, in a `for` set, escapes an operator of a `for /f` command
    /// (`('dir ^| find "x" 2^>nul')`): the command's own, so a command or a target follows it.
    #[cold]
    fn escaped_operator(&mut self, p: usize) -> bool {
        match at(self.b, p + 1) {
            b'|' | b'&' => self.want = W_CMD,
            b'<' | b'>' => {
                if self.want != W_TARGET {
                    self.resume = self.want;
                }
                self.want = W_TARGET;
            }
            _ => return false,
        }
        true
    }

    /// A number at `p` (a digit after no word byte), as bat's grammar reads one: hexadecimal's
    /// `0x`, octal's `0`, decimal; `Err` with the word's end where it isn't one.
    #[inline(never)]
    fn number(&mut self, p: usize) -> Result<usize, usize> {
        let b = self.b;
        let e = wordy_end(b, p);
        let w = &b[p..e];
        if w.len() >= 2 && w[0] == b'0' && w[1] | 0x20 == b'x' {
            if !w[2..].iter().all(u8::is_ascii_hexdigit) {
                return Err(e);
            }
            self.put(p, p + 2, HEX_MARK);
            if e > p + 2 {
                self.put(p + 2, e, HEX);
            }
        } else if w.len() >= 2 && w[0] == b'0' {
            if !w[1..].iter().all(|c| matches!(c, b'0'..=b'7')) {
                return Err(e);
            }
            self.put(p, p + 1, OCTAL_MARK);
            self.put(p + 1, e, OCTAL);
        } else if w.iter().all(u8::is_ascii_digit) {
            self.put(p, e, NUMBER);
        } else {
            return Err(e);
        }
        Ok(e)
    }

    /// `^` at `p` outside quotes: the next character escaped, or at the line's end the next
    /// line joined.
    #[inline(always)]
    fn caret(&mut self, p: usize) -> usize {
        let b = self.b;
        if p + 1 >= b.len() {
            self.put(p, p + 1, ESCAPE);
            self.continued = true;
            return p + 1;
        }
        // `^^!`: a `!` delayed expansion leaves (phase 2 leaves `^!`, phase 5 the `!`)
        let e = if b[p + 1] == b'^' && at(b, p + 2) == b'!' {
            p + 3
        } else {
            (p + 1 + char_len(b[p + 1])).min(b.len())
        };
        self.put(p, e, ESCAPE);
        e
    }

    /// A `"…"` string at `p`, to its quote or the line's end, its variables read (phase 1 and 5:
    /// `^` is a plain byte in it).
    #[inline(never)]
    fn string(&mut self, p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        self.put_hot(p, p + 1, DQ_BEGIN);
        let mut s = p + 1;
        loop {
            let e = find_in(b, s, n, *b"\"%!");
            if e > s {
                self.put(s, e, DQ);
            }
            if e >= n {
                return n;
            }
            s = match b[e] {
                b'"' => {
                    self.put_hot(e, e + 1, DQ_END);
                    return e + 1;
                }
                b'%' => self.percent(e, n),
                _ => self.bang(e, n),
            }
            .unwrap_or_else(|| {
                self.put(e, e + 1, DQ);
                e + 1
            });
        }
    }

    /// `b[s..e]` in a string's color, its variables read: a quoted `set`'s value.
    fn quoted_text(&mut self, mut s: usize, e: usize, leaf: u16) {
        let b = self.b;
        while s < e {
            let f = find_in(b, s, e, *b"%!");
            if f > s {
                self.put(s, f, leaf);
            }
            if f >= e {
                return;
            }
            s = if b[f] == b'%' {
                self.percent(f, e)
            } else {
                self.bang(f, e)
            }
            .unwrap_or_else(|| {
                self.put(f, f + 1, leaf);
                f + 1
            });
        }
    }

    /// `%` at `p`: `%%` (a `for`'s variable in its body, else an escaped `%`), a parameter
    /// (`%1`, `%~dp0`, `%*`), or a variable to the next `%` before `lim`; `None` for a `%` alone,
    /// which cmd drops.
    #[inline(never)]
    fn percent(&mut self, p: usize, lim: usize) -> Option<usize> {
        let b = self.b;
        match at(b, p + 1) {
            b'%' if p + 2 <= lim => {
                if !SOL && self.in_for() {
                    let s = p + 2;
                    let e = if at(b, s) == b'~' {
                        modifiers_end(b, s + 1).map(|m| {
                            if at(b, m).is_ascii_alphabetic() {
                                m + 1
                            } else {
                                m
                            }
                        })
                    } else if at(b, s).is_ascii_alphabetic() {
                        Some(s + 1)
                    } else {
                        None
                    };
                    if let Some(e) =
                        e.filter(|&e| e > s + usize::from(at(b, s) == b'~') && e <= lim)
                    {
                        self.put(p, s, PARAM_MARK);
                        self.put(s, e, PARAM);
                        return Some(e);
                    }
                }
                self.put(p, p + 2, ESCAPE);
                Some(p + 2)
            }
            b'0'..=b'9' | b'*' if p + 2 <= lim => {
                self.put(p, p + 1, PARAM_MARK);
                self.put(p + 1, p + 2, PARAM);
                Some(p + 2)
            }
            b'~' if let Some(m) = modifiers_end(b, p + 2)
                && at(b, m).is_ascii_digit()
                && m < lim =>
            {
                self.put(p, p + 1, PARAM_MARK);
                self.put(p + 1, m + 1, PARAM);
                Some(m + 1)
            }
            _ => {
                let q = find_in(b, p + 1, lim, *b"%");
                if q >= lim {
                    return None;
                }
                self.variable(p, q);
                Some(q + 1)
            }
        }
    }

    /// `!` at `p`: a delayed variable to the next `!` before `lim` (phase 5); `None` for a `!`
    /// alone.
    #[inline(never)]
    fn bang(&mut self, p: usize, lim: usize) -> Option<usize> {
        if !SOL && p > 0 && self.b[p - 1] == b'^' {
            // `"^!"`: phase 5 takes the `^` in quotes too
            return None;
        }
        let q = find_in(self.b, p + 1, lim, *b"!");
        if q >= lim || q == p + 1 {
            return None;
        }
        self.variable(p, q);
        Some(q + 1)
    }

    /// A variable from its mark at `p` to its mark at `q`: its name, and a modifier's pieces
    /// (`:~1,-2` a substring, `:a=b` a substitution); a delayed one's may hold `%…%` ones.
    #[inline(never)]
    fn variable(&mut self, p: usize, q: usize) {
        let b = self.b;
        if SOL {
            self.put_hot(p, p + 1, VAR_BEGIN);
            self.put(p + 1, q, VAR);
            self.put_hot(q, q + 1, VAR_END);
            return;
        }
        let c = find_in(b, p + 1, q, *b":");
        if c >= q {
            if DYNAMIC.get(&b[p + 1..q]) != 0 {
                self.put(p, p + 1, LANG_BEGIN);
                self.put(p + 1, q, LANG_VAR);
                self.put(q, q + 1, LANG_END);
            } else {
                self.put_hot(p, p + 1, VAR_BEGIN);
                self.put(p + 1, q, VAR);
                self.put_hot(q, q + 1, VAR_END);
            }
            return;
        }
        self.put_hot(p, p + 1, VAR_BEGIN);
        if c > p + 1 {
            self.put(p + 1, c, VAR);
        }
        let delayed = b[p] == b'!';
        if at(b, c + 1) == b'~' {
            self.put(c, c + 2, VAR_SEPARATOR);
            // a substring: its numbers and `,`
            let mut s = c + 2;
            while s < q {
                let x = b[s];
                if x.is_ascii_digit() || matches!(x, b'+' | b'-') && at(b, s + 1).is_ascii_digit() {
                    let mut e = s + 1;
                    while e < q && b[e].is_ascii_digit() {
                        e += 1;
                    }
                    self.put(s, e, VAR_NUMBER);
                    s = e;
                } else if x == b',' {
                    self.put(s, s + 1, VAR_SEPARATOR);
                    s += 1;
                } else if x == b'%'
                    && delayed
                    && let Some(e) = self.percent(s, q)
                {
                    s = e;
                } else {
                    self.put(s, s + 1, VAR);
                    s += 1;
                }
            }
        } else {
            self.put(c, c + 1, VAR_SEPARATOR);
            // a substitution: what's replaced, `=`, what replaces it
            let eq = find_in(b, c + 1, q, *b"=");
            self.var_text(c + 1, eq, delayed);
            if eq < q {
                self.put(eq, eq + 1, VAR_SEPARATOR);
                self.var_text(eq + 1, q, delayed);
            }
        }
        self.put_hot(q, q + 1, VAR_END);
    }

    /// A substitution's text `b[s..e]`, a delayed variable's `%…%` ones read in it.
    fn var_text(&mut self, s: usize, e: usize, delayed: bool) {
        if delayed {
            self.quoted_text(s, e, VAR_STRING);
        } else if e > s {
            self.put(s, e, VAR_STRING);
        }
    }

    /// A word after `for`: an option (`/f`, `/r`…), `/f`'s options string, `/r`'s path, or the
    /// loop's variable (`%%x`, or the prompt's `%x`).
    #[inline(never)]
    fn for_word(&mut self, p: usize) -> usize {
        let b = self.b;
        if b[p] == b'%' {
            // `%%x`, or the prompt's `%x` (one character, not a `%name%` variable)
            let double = at(b, p + 1) == b'%';
            let s = p + 1 + usize::from(double);
            let e = plain_end(b, s);
            if e > s && (double || e == s + 1 && at(b, e) != b'%') {
                self.put(p, s, PARAM_MARK);
                self.put(s, e, PARAM);
                self.want = W_IN;
                return e;
            }
        }
        self.arg(p, false)
    }

    /// `goto`'s label at `p`: `:eof` the script's end, else a label (`:` before it optional).
    #[inline(never)]
    fn goto(&mut self, p: usize) -> usize {
        let b = self.b;
        self.want = W_ARG;
        let mut s = p;
        if b[p] == b':' {
            self.put(p, p + 1, SEPARATOR);
            s = p + 1;
        }
        let e = plain_end(b, s);
        if e == s {
            return if s > p { s } else { self.arg(p, false) };
        }
        let kind = if s > p && b[s..e].eq_ignore_ascii_case(b"eof") {
            RETURN
        } else {
            FUNCTION
        };
        self.put(s, e, kind);
        e
    }

    /// What `call` calls at `p`: a label (`:name`), a command (`call set …`), or a program or
    /// script.
    #[inline(never)]
    fn call(&mut self, p: usize) -> usize {
        let b = self.b;
        if b[p] == b':' {
            self.want = W_ARG;
            self.put(p, p + 1, SEPARATOR);
            let e = plain_end(b, p + 1);
            if e > p + 1 {
                self.put(p + 1, e, FUNCTION);
            }
            return e;
        }
        let e = word_end(b, p);
        if self.lookup(p, e, AT_CMD).is_some() {
            return self.command(p);
        }
        self.want = W_ARG;
        let e = plain_end(b, p);
        if e == p {
            return self.arg(p, false);
        }
        self.put(p, e, FUNCTION);
        e
    }

    /// A word after `set`: `/a`'s expression, `/p`'s name, a quoted assignment or a name.
    #[inline(never)]
    fn set(&mut self, p: usize) -> usize {
        let b = self.b;
        match b[p] {
            b'/' if at(b, p + 1) | 0x20 == b'a' && !wordy(at(b, p + 2)) => {
                self.want = W_ARITH;
                self.arith(p + 2)
            }
            b'/' if at(b, p + 1) | 0x20 == b'p' && !wordy(at(b, p + 2)) => {
                self.want = W_SET_NAME;
                p + 2
            }
            b'"' => self.quoted_assignment(p),
            _ => self.assignment(p),
        }
    }

    /// Where the command from `p` ends: an unquoted `&`, `|`, `<`, `>` (or `)` in a block), or
    /// the line's end; and its last `"` before there, `p` for none.
    fn command_end(&self, p: usize) -> (usize, usize) {
        let b = self.b;
        let n = b.len();
        let (mut e, mut last) = (p, p);
        loop {
            // outside quotes, to a quote or what ends a command
            e = find_in(b, e, n, *b"\"^&|<>)");
            if e >= n {
                return (n, last);
            }
            match b[e] {
                b'"' => {
                    last = e;
                    // in quotes, to the closing one
                    let q = find_in(b, e + 1, n, *b"\"");
                    if q >= n {
                        return (n, last);
                    }
                    last = q;
                    e = q + 1;
                }
                b'^' => e += 2,
                b')' if self.frames == 0 => e += 1,
                _ => return (e, last),
            }
        }
    }

    /// `set name=value` (or `set /p name=prompt`) at `p`: the name to its `=`, then the value;
    /// `set name` alone, the name.
    #[inline(never)]
    fn assignment(&mut self, p: usize) -> usize {
        let b = self.b;
        // the common name, its `=` before any quote, operator or escape
        let eq = find_in(b, p, b.len(), *b"=\"^&|<>)");
        if eq < b.len() && b[eq] == b'=' && eq > p {
            self.quoted_text(p, eq, VAR);
            self.put(eq, eq + 1, ASSIGN);
            self.want = W_SET_VALUE;
            return self.set_value(eq + 1);
        }
        let (end, _) = self.command_end(p);
        let eq = find_in(b, p, end, *b"=");
        if eq >= end {
            let mut e = end;
            while e > p && ACT[usize::from(b[e - 1])] == A_BLANK {
                e -= 1;
            }
            self.want = W_ARG;
            if e > p && !b[p..e].contains(&b'"') {
                self.quoted_text(p, e, VAR);
                return e;
            }
            return self.arg(p, false);
        }
        self.quoted_text(p, eq, VAR);
        self.put(eq, eq + 1, ASSIGN);
        self.want = W_SET_VALUE;
        self.set_value(eq + 1)
    }

    /// `set`'s value from `p` to the command's end: unquoted text, its variables, strings and
    /// escapes.
    #[inline(never)]
    fn set_value(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        loop {
            let e = find_in(b, p, n, *b"\"%!^&|<>)");
            if e > p {
                self.put(p, e, UNQUOTED);
            }
            if e >= n {
                return n;
            }
            p = match b[e] {
                b'"' => self.string(e),
                b'%' => self.percent(e, n).unwrap_or_else(|| {
                    self.put(e, e + 1, UNQUOTED);
                    e + 1
                }),
                b'!' => self.bang(e, n).unwrap_or_else(|| {
                    self.put(e, e + 1, UNQUOTED);
                    e + 1
                }),
                b'^' => self.caret(e),
                b')' if self.frames == 0 => {
                    self.put(e, e + 1, UNQUOTED);
                    e + 1
                }
                _ => {
                    self.want = W_ARG;
                    return e;
                }
            };
        }
    }

    /// `set "name=value"` at `p`: a string to the command's last quote, the name and `=` read
    /// in it; what follows the quote cmd ignores.
    #[inline(never)]
    fn quoted_assignment(&mut self, p: usize) -> usize {
        let b = self.b;
        let (end, last) = self.command_end(p);
        self.want = W_ARG;
        self.put(p, p + 1, DQ_BEGIN);
        let close = if last > p { last } else { end };
        let eq = find_in(b, p + 1, close, *b"=");
        if eq < close {
            self.quoted_text(p + 1, eq, VAR);
            self.put(eq, eq + 1, ASSIGN);
            self.quoted_text(eq + 1, close, DQ);
        } else {
            self.quoted_text(p + 1, close, DQ);
        }
        if last > p {
            self.put(last, last + 1, DQ_END);
            last + 1
        } else {
            end
        }
    }

    /// `set /a`'s expression from `p` to the command's end: names, numbers, operators, groups;
    /// in quotes, `&`, `|`, `<<`, `>>` and `^` are operators too. A block's `)` unquoted ends it,
    /// as it ends any command there (phase 2).
    #[inline(never)]
    fn arith(&mut self, mut p: usize) -> usize {
        let b = self.b;
        let n = b.len();
        let mut quoted = false;
        let mut depth = 0u32;
        while p < n {
            let c = b[p];
            p = match c {
                b' ' | b'\t' | b'\r' => {
                    if quoted {
                        self.put(p, p + 1, DQ);
                    }
                    p + 1
                }
                b'"' => {
                    self.put(p, p + 1, if quoted { DQ_END } else { DQ_BEGIN });
                    quoted = !quoted;
                    p + 1
                }
                b'0'..=b'9' => match self.number(p) {
                    Ok(e) => e,
                    Err(e) => {
                        self.put(p, e, VAR);
                        e
                    }
                },
                b'%' if at(b, p + 1) == b'%' && !self.in_for() => self.operator(p, 2),
                b'%' => self.percent(p, n).unwrap_or(p + 1),
                b'!' => self.bang(p, n).unwrap_or_else(|| {
                    self.put(p, p + 1, LOGICAL);
                    p + 1
                }),
                b'^' if !quoted => {
                    if matches!(at(b, p + 1), b'^' | b'&' | b'|') {
                        // an escaped operator: `^^` xor, `^&` and, `^|` or
                        self.put(p, p + 1, ESCAPE);
                        self.operator(p + 1, 1)
                    } else {
                        self.caret(p)
                    }
                }
                b'^' | b'&' | b'|' if quoted => self.operator(p, 1),
                b'<' | b'>' if quoted => self.operator(p, 1 + usize::from(at(b, p + 1) == c)),
                b'&' | b'|' | b'<' | b'>' => {
                    self.want = W_ARG;
                    return p;
                }
                b'(' => {
                    self.put(p, p + 1, GROUP_BEGIN);
                    depth += 1;
                    p + 1
                }
                b')' if depth > 0 => {
                    self.put(p, p + 1, GROUP_END);
                    depth -= 1;
                    p + 1
                }
                b')' if !quoted && self.frames != 0 => {
                    self.want = W_ARG;
                    return p;
                }
                b')' => p + 1,
                b'+' | b'-' | b'*' | b'/' | b'~' => self.operator(p, 1),
                b'=' => {
                    self.put(p, p + 1, ASSIGN);
                    p + 1
                }
                b',' => {
                    self.put(p, p + 1, SEPARATOR);
                    p + 1
                }
                _ => {
                    let mut e = p + 1;
                    while e < n
                        && !matches!(
                            b[e],
                            b' ' | b'\t'
                                | b'\r'
                                | b'"'
                                | b'%'
                                | b'!'
                                | b'^'
                                | b'&'
                                | b'|'
                                | b'<'
                                | b'>'
                                | b'('
                                | b')'
                                | b'+'
                                | b'-'
                                | b'*'
                                | b'/'
                                | b'~'
                                | b'='
                                | b','
                        )
                    {
                        e += 1;
                    }
                    self.put(p, e, VAR);
                    e
                }
            };
        }
        n
    }

    /// An arithmetic operator of `len` bytes at `p`, augmented by a `=` after it.
    fn operator(&mut self, p: usize, len: usize) -> usize {
        let e = p + len;
        if at(self.b, e) == b'=' {
            self.put(p, e + 1, AUGMENTED);
            e + 1
        } else {
            self.put(p, e, ARITHMETIC);
            e
        }
    }
}
