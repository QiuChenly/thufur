//! The compute program a backend runs before an indirect dispatch: it
//! copies the guest's group counts into the arguments the dispatch reads,
//! or zeros where D3D executes nothing, since Vulkan leaves counts past
//! its limits undefined.
use super::blit::{global, module};
use rspirv::{
    binary::Assemble,
    dr::{Builder, Operand},
    spirv::{self, Decoration, StorageClass, Word},
};

/// The push constants, eight words: the counts' first word in their
/// buffer, an ExecuteIndirect count's word in its buffer, whether it is
/// counted and the command's index under the count, and the largest count
/// of each dimension.
pub const DISPATCH_CONSTANTS: u32 = 32;

/// The bindings in set 0, each a buffer of words: the guest's counts, the
/// arguments written, and the ExecuteIndirect count's buffer, which an
/// uncounted dispatch may bind to the counts' buffer.
pub const DISPATCH_SOURCE: u32 = 0;
pub const DISPATCH_ARGUMENTS: u32 = 1;
pub const DISPATCH_COUNT: u32 = 2;

pub fn dispatch_arguments() -> Vec<u32> {
    let (mut b, _) = module();
    let void = b.type_void();
    let uint = b.type_int(32, 0);
    let boolean = b.type_bool();
    let words = b.type_runtime_array(uint);
    b.decorate(words, Decoration::ArrayStride, [Operand::LiteralBit32(4)]);
    let buffer = b.type_struct([words]);
    b.decorate(buffer, Decoration::BufferBlock, []);
    b.member_decorate(buffer, 0, Decoration::Offset, [Operand::LiteralBit32(0)]);
    let mut bound = |binding| {
        let variable = global(&mut b, buffer, StorageClass::Uniform);
        b.decorate(
            variable,
            Decoration::DescriptorSet,
            [Operand::LiteralBit32(0)],
        );
        b.decorate(
            variable,
            Decoration::Binding,
            [Operand::LiteralBit32(binding)],
        );
        variable
    };
    let [source, arguments, count] =
        [DISPATCH_SOURCE, DISPATCH_ARGUMENTS, DISPATCH_COUNT].map(&mut bound);
    let eight = b.constant_bit32(uint, 8);
    let constants = b.type_array(uint, eight);
    b.decorate(
        constants,
        Decoration::ArrayStride,
        [Operand::LiteralBit32(4)],
    );
    let block = b.type_struct([constants]);
    b.decorate(block, Decoration::Block, []);
    b.member_decorate(block, 0, Decoration::Offset, [Operand::LiteralBit32(0)]);
    let push = global(&mut b, block, StorageClass::PushConstant);
    let indexes: Vec<Word> = (0..8).map(|v| b.constant_bit32(uint, v)).collect();
    let zero = indexes[0];
    let uniform_word = b.type_pointer(None, StorageClass::Uniform, uint);
    let push_word = b.type_pointer(None, StorageClass::PushConstant, uint);
    let function_type = b.type_function(void, []);
    let main = b
        .begin_function(void, None, spirv::FunctionControl::NONE, function_type)
        .unwrap();
    b.begin_block(None).unwrap();
    let constant = |b: &mut Builder, k: usize| {
        let at = b
            .access_chain(push_word, None, push, [zero, indexes[k]])
            .unwrap();
        b.load(uint, None, at, None, []).unwrap()
    };
    let word = |b: &mut Builder, buffer: Word, index: Word| {
        let at = b
            .access_chain(uniform_word, None, buffer, [zero, index])
            .unwrap();
        b.load(uint, None, at, None, []).unwrap()
    };
    let first = constant(&mut b, 0);
    let mut groups = [0; 3];
    let mut valid = b.constant_true(boolean);
    for (k, group) in groups.iter_mut().enumerate() {
        let index = b.i_add(uint, None, first, indexes[k]).unwrap();
        *group = word(&mut b, source, index);
        let limit = constant(&mut b, 4 + k);
        let inside = b.u_less_than_equal(boolean, None, *group, limit).unwrap();
        valid = b.logical_and(boolean, None, valid, inside).unwrap();
    }
    let at = constant(&mut b, 1);
    let total = word(&mut b, count, at);
    let counted = constant(&mut b, 2);
    let index = constant(&mut b, 3);
    let uncounted = b.i_equal(boolean, None, counted, zero).unwrap();
    let under = b.u_less_than(boolean, None, index, total).unwrap();
    let listed = b.logical_or(boolean, None, uncounted, under).unwrap();
    valid = b.logical_and(boolean, None, valid, listed).unwrap();
    for (k, group) in groups.into_iter().enumerate() {
        let value = b.select(uint, None, valid, group, zero).unwrap();
        let at = b
            .access_chain(uniform_word, None, arguments, [zero, indexes[k]])
            .unwrap();
        b.store(at, value, None, []).unwrap();
    }
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(spirv::ExecutionModel::GLCompute, main, "main", []);
    b.execution_mode(main, spirv::ExecutionMode::LocalSize, [1, 1, 1]);
    b.module().assemble()
}
