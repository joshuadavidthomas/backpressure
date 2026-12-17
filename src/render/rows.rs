//! Ranked rows cut to the number asked for, with what the cut left out.

use std::io::Write;

use super::ResolvedColor;
use super::format::Commas;
use super::format::new_buffer;
use super::format::write_dim_fmt;
use crate::error::Error;

/// The rows a table shows, and how many there were to show.
pub(super) struct RankedRows<T> {
    shown: Vec<T>,
    total: usize,
}

impl<T> RankedRows<T> {
    /// The first `top` of `rows`, or all of them.
    pub(super) fn new(mut rows: Vec<T>, top: Option<usize>) -> Self {
        let total = rows.len();
        if let Some(limit) = top {
            rows.truncate(limit);
        }
        Self { shown: rows, total }
    }

    pub(super) fn shown(&self) -> &[T] {
        &self.shown
    }

    pub(super) fn into_shown(self) -> Vec<T> {
        self.shown
    }

    /// Say how many rows there are when some were left out. `noun` names them, such as
    /// `functions`.
    pub(super) fn write_cut<W: Write>(
        &self,
        noun: &str,
        color: ResolvedColor,
        writer: &mut W,
    ) -> Result<(), Error> {
        if self.shown.len() == self.total {
            return Ok(());
        }
        let mut line = new_buffer(color);
        write_dim_fmt(
            &mut line,
            format_args!(
                "\nShowing {} of {} {noun}. --all shows every one.\n",
                Commas::usize(self.shown.len()),
                Commas::usize(self.total),
            ),
        )?;
        writer.write_all(line.as_slice()).map_err(Error::Write)
    }
}
