//! hexdump, as util-linux and BusyBox print it, which the stock recovery's
//! toybox lacks: a file's bytes, or what comes in, in hex. `-C` prints each
//! 16 bytes with their offset, in hex and as text; without it, as 16-bit
//! words. A line the same as the one before prints as `*`, unless `-v`.
//! `-s` skips that many bytes first and `-n` reads no more than that; each
//! takes decimal, or hex after `0x`.

use super::Io;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

const USAGE: &str = "usage: hexdump [-Cv] [-n LENGTH] [-s OFFSET] [FILE]...";

/// What the command was asked.
struct Asked {
    canonical: bool,
    every: bool,
    length: Option<u64>,
    skip: u64,
    files: Vec<OsString>,
}

fn number(text: &str) -> Option<u64> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

fn asked(args: &[OsString]) -> Result<Asked, String> {
    let mut a = Asked { canonical: false, every: false, length: None, skip: 0, files: Vec::new() };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let text = arg.to_string_lossy();
        if text == "--" {
            a.files.extend(it.cloned());
            break;
        }
        let Some(flags) = text.strip_prefix('-').filter(|f| !f.is_empty()) else {
            a.files.push(arg.clone());
            continue;
        };
        for (at, c) in flags.char_indices() {
            match c {
                'C' => a.canonical = true,
                'v' => a.every = true,
                'n' | 's' => {
                    // The value follows at once, or is the next argument.
                    let rest = &flags[at + 1..];
                    let value = if rest.is_empty() { it.next().map(|v| v.to_string_lossy().into_owned()) } else { Some(rest.to_string()) };
                    let n = value.as_deref().and_then(number).ok_or_else(|| format!("-{c} takes a number"))?;
                    if c == 'n' { a.length = Some(n) } else { a.skip = n }
                    break;
                }
                other => return Err(format!("unknown option -{other}")),
            }
        }
    }
    Ok(a)
}

/// The bytes of one line, in the format asked.
fn line(out: &mut dyn Write, offset: u64, bytes: &[u8], canonical: bool) -> io::Result<()> {
    if canonical {
        write!(out, "{offset:08x} ")?;
        for k in 0..16 {
            if k == 8 {
                write!(out, " ")?;
            }
            match bytes.get(k) {
                Some(b) => write!(out, " {b:02x}")?,
                None => write!(out, "   ")?,
            }
        }
        let text: String = bytes.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
        writeln!(out, "  |{text}|")
    } else {
        write!(out, "{offset:07x}")?;
        for pair in bytes.chunks(2) {
            let word = u16::from(pair[0]) | pair.get(1).map_or(0, |&b| u16::from(b) << 8);
            write!(out, " {word:04x}")?;
        }
        // A short last line keeps the width of a whole one, as util-linux
        // prints it.
        write!(out, "{}", " ".repeat(5 * (8 - bytes.len().div_ceil(2))))?;
        writeln!(out)
    }
}

/// Print what `input` gives, `a.length` bytes of it at most, its offsets
/// counted from `start`.
fn dump(input: &mut dyn Read, out: &mut dyn Write, a: &Asked, start: u64) -> io::Result<u64> {
    let mut offset = start;
    let mut left = a.length.unwrap_or(u64::MAX);
    let mut last: Option<Vec<u8>> = None;
    let mut starred = false;
    let mut buf = [0u8; 16];
    while left > 0 {
        let want = left.min(16) as usize;
        let mut got = 0;
        while got < want {
            match input.read(&mut buf[got..want]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if got == 0 {
            break;
        }
        let bytes = &buf[..got];
        if !a.every && got == 16 && last.as_deref() == Some(bytes) {
            if !starred {
                writeln!(out, "*")?;
                starred = true;
            }
        } else {
            line(out, offset, bytes, a.canonical)?;
            starred = false;
        }
        last = Some(bytes.to_vec());
        offset += got as u64;
        left -= got as u64;
        if got < want {
            break;
        }
    }
    if a.canonical { writeln!(out, "{offset:08x}")? } else { writeln!(out, "{offset:07x}")? }
    Ok(offset)
}

/// Skip `n` bytes of `input`, by seeking where it can.
fn skip(input: &mut File, n: u64) -> io::Result<()> {
    if n > 0 && input.seek(SeekFrom::Start(n)).is_err() {
        io::copy(&mut Read::by_ref(input).take(n), &mut io::sink())?;
    }
    Ok(())
}

pub(super) fn run(args: &[OsString], io: &mut Io) -> i32 {
    let a = match asked(args) {
        Ok(a) => a,
        Err(why) => {
            let _ = writeln!(io.errors, "hexdump: {why}\n{USAGE}");
            return 1;
        }
    };
    let done = if a.files.is_empty() {
        let input = &mut io.input;
        io::copy(&mut Read::by_ref(input).take(a.skip), &mut io::sink()).and_then(|_| dump(*input, io.output, &a, a.skip))
    } else {
        // The files are dumped one after another, as one, as hexdump does;
        // the skip applies to the first.
        let mut joined: Vec<u8> = Vec::new();
        for (k, name) in a.files.iter().enumerate() {
            let read = File::open(name).and_then(|mut f| {
                if k == 0 {
                    skip(&mut f, a.skip)?;
                }
                let room = a.length.map_or(u64::MAX, |n| n.saturating_sub(joined.len() as u64));
                Read::by_ref(&mut f).take(room).read_to_end(&mut joined)
            });
            if let Err(e) = read {
                let _ = writeln!(io.errors, "hexdump: {}: {e}", name.to_string_lossy());
                return 1;
            }
        }
        dump(&mut joined.as_slice(), io.output, &a, a.skip)
    };
    match done.and_then(|_| io.output.flush()) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(io.errors, "hexdump: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(args: &[&str], input: &[u8]) -> (i32, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut input, mut output, mut errors) = (input, Vec::new(), Vec::new());
        let status = run(&args, &mut Io { input: &mut input, output: &mut output, errors: &mut errors });
        (status, String::from_utf8(output).unwrap())
    }

    /// As util-linux 2.37.2's hexdump prints the same bytes.
    #[test]
    fn the_canonical_dump_reads_as_util_linux_prints_it() {
        let bytes: Vec<u8> = (0..40u8).chain(*b"Skyward\n").collect();
        let (status, out) = ran(&["-C"], &bytes);
        assert_eq!(status, 0);
        assert_eq!(
            out,
            "00000000  00 01 02 03 04 05 06 07  08 09 0a 0b 0c 0d 0e 0f  |................|\n\
             00000010  10 11 12 13 14 15 16 17  18 19 1a 1b 1c 1d 1e 1f  |................|\n\
             00000020  20 21 22 23 24 25 26 27  53 6b 79 77 61 72 64 0a  | !\"#$%&'Skyward.|\n\
             00000030\n"
        );
        let (_, out) = ran(&["-C"], b"abc");
        assert_eq!(out, "00000000  61 62 63                                          |abc|\n00000003\n");
    }

    #[test]
    fn repeated_lines_print_once_as_a_star_unless_every_one_is_asked_for() {
        let zeros = vec![0u8; 64];
        assert_eq!(ran(&["-C"], &zeros).1, "00000000  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  |................|\n*\n00000040\n");
        assert_eq!(ran(&["-Cv"], &zeros).1.lines().count(), 5);
        assert_eq!(ran(&[], &zeros).1, "0000000 0000 0000 0000 0000 0000 0000 0000 0000\n*\n0000040\n");
    }

    #[test]
    fn without_c_it_prints_little_endian_words() {
        assert_eq!(ran(&[], b"ABCDE").1, format!("0000000 4241 4443 0045{}\n0000005\n", " ".repeat(25)));
    }

    #[test]
    fn skip_and_length_take_decimal_or_hex() {
        let bytes: Vec<u8> = (0..=255u8).collect();
        assert_eq!(ran(&["-C", "-s", "0x41", "-n", "3"], &bytes).1, "00000041  41 42 43                                          |ABC|\n00000044\n");
        assert_eq!(ran(&["-C", "-s65", "-n3"], &bytes).1, "00000041  41 42 43                                          |ABC|\n00000044\n");
        assert_eq!(ran(&["-x"], &bytes).0, 1, "an option it does not know");
        assert_eq!(ran(&["-n"], &bytes).0, 1, "-n without a number");
    }
}
