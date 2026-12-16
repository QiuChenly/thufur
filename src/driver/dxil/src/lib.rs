//! DXIL as SM5.1 tokens: the guest's driver turns a shader model 6 program into
//! what the device already validates and translates, so the host never parses
//! LLVM bitcode. The program is LLVM 3.7 bitcode in a DXBC part, in SSA form on
//! a reducible control-flow graph.
mod bitstream;
pub mod container;
mod declare;
mod entry;
mod lower;
pub mod module;
mod ops;
mod registers;
mod resources;
pub mod structure;
mod tokens;
mod wave;
mod wide;

pub use declare::lower;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Malformed(&'static str),
    /// A valid program using something this front end does not lower.
    Unsupported(&'static str),
}

pub type Result<T> = core::result::Result<T, Error>;
