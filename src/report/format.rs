use std::cmp::Ordering;
use std::fmt;
use std::io::Write;

use camino::Utf8Path;
use num_bigint::BigUint;
use serde::Serialize;
use tabwriter::TabWriter;
use termcolor::Buffer;
use termcolor::Color;
use termcolor::ColorSpec;
use termcolor::WriteColor;

use crate::error::Error;

use super::ResolvedColor;

pub(super) fn write_extensions(buf: &mut Buffer, extensions: &[String]) -> Result<(), Error> {
    for (idx, ext) in extensions.iter().enumerate() {
        if idx > 0 {
            write!(buf, ", ").map_err(Error::Write)?;
        }
        write!(buf, ".{ext}").map_err(Error::Write)?;
    }
    Ok(())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Display percentages only need approximate floating-point precision."
)]
pub(super) fn pct_of(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (part as f64) * 100.0 / (total as f64)
    }
}

pub(super) fn write_dim_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled_fmt(buf, &spec, args)
}

pub(super) fn write_yellow_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Yellow));
    write_styled_fmt(buf, &spec, args)
}

pub(super) fn write_peak_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Yellow)).set_bold(true);
    write_styled_fmt(buf, &spec, args)
}

pub(super) fn new_buffer(color: ResolvedColor) -> Buffer {
    match color {
        ResolvedColor::Ansi => Buffer::ansi(),
        ResolvedColor::Plain => Buffer::no_color(),
    }
}

pub(super) fn flush_aligned_table<W: Write>(buffer: &Buffer, writer: &mut W) -> Result<(), Error> {
    let raw = buffer.as_slice();
    let mut tw = TabWriter::new(Vec::with_capacity(raw.len() + raw.len() / 4))
        .padding(2)
        .ansi(true);
    tw.write_all(raw).map_err(Error::Write)?;
    tw.flush().map_err(Error::Write)?;
    let aligned = tw
        .into_inner()
        .map_err(|err| Error::Write(std::io::Error::new(err.error().kind(), err.to_string())))?;
    // Padding an empty last cell, such as the location half of the `worst` heading, would
    // otherwise leave trailing spaces.
    for line in aligned.split_inclusive(|&byte| byte == b'\n') {
        let (content, newline) = line
            .strip_suffix(b"\n")
            .map_or((line, &b""[..]), |content| (content, &b"\n"[..]));
        writer
            .write_all(content.trim_ascii_end())
            .map_err(Error::Write)?;
        writer.write_all(newline).map_err(Error::Write)?;
    }
    Ok(())
}

pub(super) fn write_heading(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Magenta)).set_bold(true);
    write_styled(buf, &spec, text)
}

pub(super) fn write_heading_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Magenta)).set_bold(true);
    write_styled_fmt(buf, &spec, args)
}

pub(super) fn write_cyan(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Cyan));
    write_styled(buf, &spec, text)
}

pub(super) fn write_dim(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled(buf, &spec, text)
}

pub(super) fn write_dim_location(
    buf: &mut Buffer,
    file: &Utf8Path,
    line: usize,
) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled_fmt(buf, &spec, format_args!("{file}:{line}\n"))
}

pub(super) fn write_delta_fmt(
    buf: &mut Buffer,
    delta: i128,
    args: fmt::Arguments<'_>,
) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    match delta.cmp(&0) {
        Ordering::Greater => {
            spec.set_fg(Some(Color::Red));
            write_styled_fmt(buf, &spec, args)
        }
        Ordering::Less => {
            spec.set_fg(Some(Color::Green));
            write_styled_fmt(buf, &spec, args)
        }
        Ordering::Equal => buf.write_fmt(args).map_err(Error::Write),
    }
}

fn write_styled(buf: &mut Buffer, spec: &ColorSpec, text: &str) -> Result<(), Error> {
    buf.set_color(spec).map_err(Error::Write)?;
    buf.write_all(text.as_bytes()).map_err(Error::Write)?;
    buf.reset().map_err(Error::Write)?;
    Ok(())
}

fn write_styled_fmt(
    buf: &mut Buffer,
    spec: &ColorSpec,
    args: fmt::Arguments<'_>,
) -> Result<(), Error> {
    buf.set_color(spec).map_err(Error::Write)?;
    buf.write_fmt(args).map_err(Error::Write)?;
    buf.reset().map_err(Error::Write)?;
    Ok(())
}

pub(super) fn write_avg(buf: &mut Buffer, value: f64) -> Result<(), Error> {
    if !value.is_finite() {
        buf.write_all(b"inf").map_err(Error::Write)?;
    } else if value >= 100.0 {
        // Round, then group digits the same way as the `max` column.
        write_big_decimal(buf, &format!("{value:.0}"))?;
    } else {
        write!(buf, "{value:.1}").map_err(Error::Write)?;
    }
    Ok(())
}

/// A count displayed with thousands commas, such as `3,080`, using a stack buffer.
pub(super) struct Commas(u64);

impl Commas {
    pub(super) fn usize(value: usize) -> Self {
        Self(u64::try_from(value).unwrap_or(u64::MAX))
    }
}

impl fmt::Display for Commas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Max `u64` with commas is `18,446,744,073,709,551,615` (26 bytes).
        let mut scratch = [0u8; 26];
        let mut pos = scratch.len();
        let mut group = 0u8;
        let mut value = self.0;

        loop {
            if group == 3 {
                pos -= 1;
                scratch[pos] = b',';
                group = 0;
            }
            pos -= 1;
            scratch[pos] = b'0' + u8::try_from(value % 10).unwrap_or(0);
            value /= 10;
            group += 1;
            if value == 0 {
                break;
            }
        }

        // Every byte written above is an ASCII digit or comma.
        f.write_str(std::str::from_utf8(&scratch[pos..]).unwrap_or_default())
    }
}

pub(super) fn write_commas_u64(buf: &mut Buffer, value: u64) -> Result<(), Error> {
    write!(buf, "{}", Commas(value)).map_err(Error::Write)
}

pub(super) fn write_commas_usize(buf: &mut Buffer, value: usize) -> Result<(), Error> {
    write!(buf, "{}", Commas::usize(value)).map_err(Error::Write)
}

pub(super) fn write_big_npath(buf: &mut Buffer, value: &BigUint) -> Result<(), Error> {
    if let Ok(small) = u64::try_from(value)
        && small <= 999_999_999
    {
        return write_commas_u64(buf, small);
    }
    let digits = value.to_string();
    write_big_decimal(buf, &digits)
}

pub(super) fn write_optional_big_decimal(
    buf: &mut Buffer,
    digits: Option<&str>,
) -> Result<(), Error> {
    match digits {
        Some(value) => write_big_decimal(buf, value),
        None => write!(buf, "-").map_err(Error::Write),
    }
}

pub(super) fn write_big_decimal(buf: &mut Buffer, digits: &str) -> Result<(), Error> {
    if digits.len() > 9 {
        let first = digits.get(0..1).unwrap_or("0");
        let second = digits.get(1..2).unwrap_or("0");
        let exp = digits.len().saturating_sub(1);
        write!(buf, "{first}.{second}e{exp}").map_err(Error::Write)?;
        return Ok(());
    }

    let bytes = digits.as_bytes();
    let len = bytes.len();
    for (idx, &byte) in bytes.iter().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            buf.write_all(b",").map_err(Error::Write)?;
        }
        buf.write_all(&[byte]).map_err(Error::Write)?;
    }
    Ok(())
}

/// Write `value` as pretty-printed JSON followed by a newline.
pub(super) fn write_json<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), Error> {
    serde_json::to_writer_pretty(&mut *writer, value)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}
