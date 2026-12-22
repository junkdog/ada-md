//! `ada-hex [FILE]`: the view of a binary file, in a terminal's colors, or for ada (`--view`).

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io::{self, BufRead, BufReader, BufWriter, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ada_hex::ansi::Ansi;
use ada_hex::view::{Writer, shown};
use ada_hex::{As, Input, show};

const USAGE: &str = "\
usage: ada-hex [options] [FILE | -]

Shows what a binary file holds: ASN.1 (DER, PEM) and CBOR (COSE) as a tree of its items, and
every file's bytes as hex, colored by what they are. Reads stdin when FILE is `-` or omitted.

options:
  -f, --format NAME  read FILE as asn1, cbor, cwt (a CWT or its claims) or hex (hex alone), not
                     as what it looks like
  -s, --skip N       start N bytes into FILE; a tree counts its offsets from there. N is decimal,
                     or hex after 0x
  -n, --length N     read N bytes at most
      --name NAME    what the view's title calls stdin
      --color WHEN   auto (a terminal), always or never
      --view         write the view as ada reads it
  -h, --help         show this help
  -V, --version      show the version
";

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    file: Option<PathBuf>,
    /// Stdin's name.
    name: Option<String>,
    format: Option<As>,
    skip: u64,
    length: Option<u64>,
    /// `None` for auto.
    color: Option<bool>,
    view: bool,
    help: bool,
    version: bool,
}

/// The short options that take a value, which may be stuck to them: `-fhex`.
const VALUED: [&str; 3] = ["-f", "-s", "-n"];

/// How many bytes `text` says: `4096` or `0x1000`.
fn number(text: &str) -> Option<u64> {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let (digits, radix) = hex.map_or((text, 10), |digits| (digits, 16));
    // `from_str_radix` takes a sign
    let is_digits = digits.bytes().all(|b| b.is_ascii_hexdigit());
    is_digits.then(|| u64::from_str_radix(digits, radix).ok())?
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut args = args.into_iter();
    let (mut only_files, mut named) = (false, false);
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if only_files || text == "-" || !text.starts_with('-') {
            if named {
                return Err(format!(
                    "unexpected argument `{text}`: ada-hex shows one file"
                ));
            }
            named = true;
            out.file = (only_files || text != "-").then(|| arg.into());
            continue;
        }
        let stuck = VALUED.iter().find_map(|flag| {
            let value = text.strip_prefix(flag)?;
            (!value.is_empty()).then_some((*flag, value))
        });
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => match stuck {
                Some((flag, value)) => (flag, Some(value.to_owned())),
                None => (&*text, None),
            },
        };
        let mut value = || {
            let next = || args.next().map(|v| v.to_string_lossy().into_owned());
            (inline.clone().or_else(next)).ok_or_else(|| format!("{flag} needs a value"))
        };
        let bytes = |text: String| {
            let n = number(&text);
            n.ok_or_else(|| format!("{flag} `{text}` is no number of bytes: 4096 or 0x1000"))
        };
        let alone = || match &inline {
            Some(_) => Err(format!("{flag} takes no value")),
            None => Ok(true),
        };
        match flag {
            "--" => only_files = alone()?,
            "-f" | "--format" => {
                let name = value()?;
                let format = As::named(&name);
                let named = format.ok_or(format!("no format `{name}`: asn1, cbor, cwt or hex"))?;
                out.format = Some(named);
            }
            "-s" | "--skip" => out.skip = bytes(value()?)?,
            "-n" | "--length" => out.length = Some(bytes(value()?)?),
            "--name" => out.name = Some(value()?),
            "--color" => {
                out.color = match &*value()? {
                    "auto" => None,
                    "always" => Some(true),
                    "never" => Some(false),
                    other => return Err(format!("no --color `{other}`: auto, always or never")),
                }
            }
            "--view" => out.view = alone()?,
            "-h" | "--help" => out.help = alone()?,
            "-V" | "--version" => out.version = alone()?,
            _ => {
                return Err(format!(
                    "unknown option `{text}` (ada-hex --help lists them)"
                ));
            }
        }
    }
    Ok(out)
}

/// A writer that tells whether an error is its own, not the input's.
struct Out<'a, W> {
    inner: W,
    failed: &'a Cell<bool>,
}

impl<W: Write> Write for Out<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes);
        written.inspect_err(|e| self.failed.set(e.kind() != io::ErrorKind::Interrupted))
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.inner.flush();
        flushed.inspect_err(|_| self.failed.set(true))
    }
}

/// Read `n` bytes of `input` and drop them.
fn pass(input: &mut impl Read, n: u64) -> io::Result<()> {
    io::copy(&mut input.take(n), &mut io::sink()).map(|_| ())
}

fn run(args: &Args, failed: &Cell<bool>) -> io::Result<()> {
    let (name, size, input): (_, _, Box<dyn BufRead>) = match &args.file {
        Some(path) => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let mut file = File::open(path)?;
            let meta = file.metadata().ok().filter(Metadata::is_file);
            let size = meta.map(|meta| meta.len().saturating_sub(args.skip));
            // a pipe can't be sought
            if args.skip > 0 && file.seek(SeekFrom::Start(args.skip)).is_err() {
                pass(&mut file, args.skip)?;
            }
            let file = BufReader::new(file);
            (name.to_string_lossy(), size, Box::new(file))
        }
        None => {
            let name = args.name.as_deref().unwrap_or("stdin");
            let mut stdin = io::stdin().lock();
            pass(&mut stdin, args.skip)?;
            (name.into(), None, Box::new(stdin))
        }
    };
    let most = args.length.unwrap_or(u64::MAX);
    let of = Input {
        name: &name,
        skipped: args.skip,
        size: size.map(|size| size.min(most)),
    };
    let input = input.take(most);
    let stdout = io::stdout().lock();
    let color = args.color.unwrap_or_else(|| {
        let asked_not = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        stdout.is_terminal() && !asked_not
    });
    let inner = stdout;
    let mut out = BufWriter::with_capacity(1 << 16, Out { inner, failed });
    match args.view {
        true => show(of, input, args.format, &mut Writer::new(&mut out))?,
        false => show(of, input, args.format, &mut Ansi::new(&mut out, color))?,
    }
    out.flush()
}

/// Say what went wrong, the escapes of a file's name or an argument written out.
fn say(error: &str) {
    eprintln!("ada-hex: {}", shown(error));
}

fn main() -> ExitCode {
    let args = match parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            say(&e);
            return ExitCode::from(2);
        }
    };
    let said = match () {
        () if args.help => Some(USAGE.to_owned()),
        () if args.version => Some(format!("ada-hex {}\n", env!("CARGO_PKG_VERSION"))),
        () => None,
    };
    let failed = Cell::new(said.is_some());
    let result = match said {
        Some(said) => io::stdout().write_all(said.as_bytes()),
        None => run(&args, &failed),
    };
    match result {
        // a reader that has seen enough, as `head`
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            let name = match failed.get() {
                true => Path::new("stdout"),
                false => args.file.as_deref().unwrap_or(Path::new("stdin")),
            };
            say(&format!("{}: {e}", name.display()));
            ExitCode::from(1)
        }
        _ => ExitCode::SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ada_tlv::Format;

    #[test]
    fn arguments() {
        let args = |list: &[&str]| parse(list.iter().map(OsString::from));
        let cbor = Some(As::Format(Format::Cbor));
        let got = args(&["--view", "-f", "cbor", "--", "-x"]).unwrap();
        assert_eq!(
            (got.view, got.format, got.file),
            (true, cbor, Some("-x".into()))
        );
        assert_eq!(args(&["-"]).unwrap(), Args::default());
        let got = args(&["--name", "-x", "-"]).unwrap();
        assert_eq!((got.name.as_deref(), got.file), (Some("-x"), None));
        assert_eq!(args(&["--color=always", "a"]).unwrap().color, Some(true));
        let got = args(&["-fhex", "-s0x10", "--length=20"]).unwrap();
        let read = (got.format, got.skip, got.length);
        assert_eq!(read, (Some(As::Hex), 16, Some(20)));
        for bad in [
            &["a", "b"][..],
            &["-", "b"],
            &["-f"],
            &["-f", "x"],
            &["-fx"],
            &["--nope"],
            &["--color", "x"],
            &["--view=0"],
            &["--help="],
            &["-s", "+1"],
            &["-s", "0x"],
            &["-n", "1k"],
            &["-hx"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }
}
