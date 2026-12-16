//! The layouts of the records the C headers declare by hand, taken from
//! their Rust definitions, and the C checks that hold the headers to them.
use std::fmt::Write;

pub use crate::ffi::RECORDS;

/// One record as Rust lays it out, by its C name and header.
pub struct Record {
    pub header: &'static str,
    pub name: &'static str,
    pub size: usize,
    pub align: usize,
    /// Each field's C name and offset.
    pub fields: &'static [(&'static str, usize)],
}

/// Lists records by header: `"header.h" { CName = path::Rust { field, rust
/// => c_field } }`, where the Rust type defaults to the C name.
#[macro_export]
macro_rules! c_records {
    ($($header:literal { $($name:ident $(= $rust:path)? { $($fields:tt)* })* })*) => {
        &[$($($crate::c_records!(@record $header, $name, $($rust,)? $name, { $($fields)* }),)*)*]
    };
    (@record $header:literal, $name:ident, $rust:path, $($_:ident,)?
        { $($field:ident $(=> $c:ident)?),* $(,)? }) => {
        $crate::layout::Record {
            header: $header,
            name: stringify!($name),
            size: size_of::<$rust>(),
            align: align_of::<$rust>(),
            fields: &[$((
                $crate::c_records!(@field $field $($c)?),
                ::std::mem::offset_of!($rust, $field),
            )),*],
        }
    };
    (@field $field:ident) => { stringify!($field) };
    (@field $field:ident $c:ident) => { stringify!($c) };
}

/// A C file that includes each record's header and fails to compile unless
/// every record matches its Rust layout.
pub fn c_checks(tables: &[&[Record]]) -> String {
    let records = || tables.iter().copied().flatten();
    let mut headers: Vec<_> = records().map(|record| record.header).collect();
    headers.sort_unstable();
    headers.dedup();
    let mut out = String::from("/* Generated from the Rust records; do not edit. */\n");
    out.push_str("#include <stddef.h>\n");
    for header in headers {
        let _ = writeln!(out, "#include \"thufur/{header}\"");
    }
    for Record {
        name,
        size,
        align,
        fields,
        ..
    } in records()
    {
        let _ = writeln!(
            out,
            "_Static_assert(sizeof({name}) == {size} && _Alignof({name}) == {align}, \"{name}\");"
        );
        for (field, offset) in *fields {
            let _ = writeln!(
                out,
                "_Static_assert(offsetof({name}, {field}) == {offset}, \"{name}.{field}\");"
            );
        }
    }
    out
}
