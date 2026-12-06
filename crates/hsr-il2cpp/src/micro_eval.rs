#![allow(clippy::cast_possible_wrap)]
//! Safe-Rust `iced-x86` symbolic/concrete integer ALU micro-evaluator.
//!
//! Used during cold bootstrap to recover per-build `s_GlobalMetadataHeader` masks,
//! per-index LCG key generators, QWORD-XOR string cipher parameters, and record field
//! deobfuscation formulas directly from `GameAssembly.dll` machine code — with zero
//! hardcoded RVAs, zero hardcoded keys, and `#![forbid(unsafe_code)]`.

use iced_x86::{Instruction, MemorySize, Mnemonic, OpKind, Register};
use std::collections::HashMap;

/// A single pure integer ALU operation in a compiled formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AluOp {
    /// `acc = acc.wrapping_add(imm)`
    AddImm(u64),
    /// `acc = acc.wrapping_sub(imm)`
    SubImm(u64),
    /// `acc = imm.wrapping_sub(acc)`
    SubFromImm(u64),
    /// `acc ^= imm`
    XorImm(u64),
    /// `acc = acc.wrapping_mul(imm)`
    MulImm(u64),
    /// `acc <<= shift`
    Shl(u8),
    /// Logical right shift `acc >>= shift`
    Shr(u8),
    /// Arithmetic right shift on low 32 bits, zero-extended to 64 bits.
    Sar32(u8),
    /// Arithmetic right shift on 64 bits.
    Sar64(u8),
    /// `acc &= imm`
    AndImm(u64),
    /// `acc &= 0xffff_ffff`
    Mask32,
    /// `acc &= 0xffff`
    Mask16,
    /// `acc &= 0xff`
    Mask8,
    /// Sign-extend low 32 bits to 64 bits.
    SignExt32,
    /// Sign-extend low 16 bits to 64 bits.
    SignExt16,
    /// Sign-extend low 8 bits to 64 bits.
    SignExt8,
    /// `acc = acc.wrapping_add(key)`
    AddKey,
    /// `acc = acc.wrapping_sub(key)`
    SubKey,
    /// `acc = key.wrapping_sub(acc)`
    SubFromKey,
    /// `acc ^= key`
    XorKey,
}

/// A compiled, allocation-free integer formula `f(input, key) -> u64`.
///
/// Extracted dynamically from x86-64 ALU instruction chains and evaluated in a tight loop
/// over hundreds of thousands of metadata records (~2 ns/record).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AluProgram {
    /// Sequence of integer operations applied in order to `input`.
    pub ops: Vec<AluOp>,
}

impl AluProgram {
    /// Creates an identity program (`f(x, _) = x`).
    #[must_use]
    pub fn identity() -> Self {
        Self { ops: Vec::new() }
    }

    /// Evaluates the compiled formula on `(input, key)`.
    #[inline]
    #[must_use]
    pub fn eval(&self, input: u64, key: u64) -> u64 {
        let mut acc = input;
        for &op in &self.ops {
            acc = match op {
                AluOp::AddImm(c) => acc.wrapping_add(c),
                AluOp::SubImm(c) => acc.wrapping_sub(c),
                AluOp::SubFromImm(c) => c.wrapping_sub(acc),
                AluOp::XorImm(c) => acc ^ c,
                AluOp::MulImm(c) => acc.wrapping_mul(c),
                AluOp::Shl(s) => acc.wrapping_shl(u32::from(s)),
                AluOp::Shr(s) => acc.wrapping_shr(u32::from(s)),
                AluOp::Sar32(s) => u64::from((acc as i32).wrapping_shr(u32::from(s)) as u32),
                AluOp::Sar64(s) => (acc as i64).wrapping_shr(u32::from(s)) as u64,
                AluOp::AndImm(m) => acc & m,
                AluOp::Mask32 => acc & 0xffff_ffff,
                AluOp::Mask16 => acc & 0xffff,
                AluOp::Mask8 => acc & 0xff,
                AluOp::SignExt32 => i64::from(acc as i32) as u64,
                AluOp::SignExt16 => i64::from(acc as i16) as u64,
                AluOp::SignExt8 => i64::from(acc as i8) as u64,
                AluOp::AddKey => acc.wrapping_add(key),
                AluOp::SubKey => acc.wrapping_sub(key),
                AluOp::SubFromKey => key.wrapping_sub(acc),
                AluOp::XorKey => acc ^ key,
            };
        }
        acc
    }

    /// Evaluates and truncates to `u32`.
    #[inline]
    #[must_use]
    pub fn eval_u32(&self, input: u64, key: u64) -> u32 {
        self.eval(input, key) as u32
    }

    /// Evaluates and returns signed `i32`.
    #[inline]
    #[must_use]
    pub fn eval_i32(&self, input: u64, key: u64) -> i32 {
        self.eval(input, key) as i32
    }

    /// Evaluates and truncates to `u16`.
    #[inline]
    #[must_use]
    pub fn eval_u16(&self, input: u64, key: u64) -> u16 {
        self.eval(input, key) as u16
    }

    /// Evaluates and returns signed `i16`.
    #[inline]
    #[must_use]
    pub fn eval_i16(&self, input: u64, key: u64) -> i16 {
        self.eval(input, key) as i16
    }

    /// Evaluates and truncates to `u8`.
    #[inline]
    #[must_use]
    pub fn eval_u8(&self, input: u64, key: u64) -> u8 {
        self.eval(input, key) as u8
    }
}

/// Synthetic base pointer identity tracked through registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PtrTag {
    /// `s_GlobalMetadataHeader` (`0x208` bytes in `.rdata`)
    MetaHdr,
    /// `s_GlobalMetadata` (`global-metadata.dat` after header skip)
    GlobalMeta,
    /// `s_StartupMetadata` (`startup-metadata.dat` base)
    StartupMeta,
    /// `s_Il2CppMetadataRegistration`
    MetaReg,
    /// `s_Il2CppCodeRegistration`
    CodeReg,
    /// `s_CodeGenModule`
    CodeGenMod,
    /// Synthetic stack frame base (`rsp` / `rbp`)
    Stack,
    /// Synthetic record pointer (e.g., `TypeDef*`, `MethodDef*`, `ImageDef*`)
    Record,
    /// Synthetic output struct pointer (e.g., `Il2CppClass*`, `Il2CppImage*`, `MethodInfo*`)
    OutStruct,
    /// Decoded table pointer inside `GlobalMeta` or `StartupMeta`
    Table(usize),
}

/// Symbolic provenance of a register or stack slot value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymOrigin {
    /// Known compile-time / concrete constant (possibly derived from `MetaHdr`).
    Const,
    /// Symbolic pointer `PtrTag + disp`.
    Ptr(PtrTag),
    /// Primary symbolic scalar input (e.g. loop index `idx` or string `offset`).
    Input,
    /// Secondary symbolic scalar key (e.g. per-index LCG output `k`).
    Key,
    /// Field loaded from `[PtrTag + offset]` (width in bytes: 1/2/4/8).
    MemLoad {
        /// Base object tag.
        base: PtrTag,
        /// Byte offset within the record/struct.
        offset: i64,
        /// Load width in bytes.
        width: u8,
    },
    /// Untracked / opaque value (e.g. produced by dead `.upx0` junk instructions).
    Unknown,
}

/// Combined concrete + symbolic value held in a 64-bit GPR or stack slot.
#[derive(Debug, Clone)]
pub struct SymVal {
    /// Concrete 64-bit value (computed against real `hdr_bytes` / synthetic bases).
    pub concrete: u64,
    /// Symbolic origin.
    pub origin: SymOrigin,
    /// ALU operation chain applied to `origin` (meaningful for `Input`, `Key`, `MemLoad`).
    pub ops: Vec<AluOp>,
    /// Pointer displacement when `origin == SymOrigin::Ptr(_)`.
    pub ptr_disp: i64,
    /// Header offset if this value was read from `MetaHdr`.
    pub hdr_off: Option<usize>,
}

impl SymVal {
    /// Concrete constant value.
    #[must_use]
    pub fn constant(v: u64) -> Self {
        Self {
            concrete: v,
            origin: SymOrigin::Const,
            ops: Vec::new(),
            ptr_disp: 0,
            hdr_off: None,
        }
    }

    /// Unknown / opaque value.
    #[must_use]
    pub fn unknown() -> Self {
        Self {
            concrete: 0,
            origin: SymOrigin::Unknown,
            ops: Vec::new(),
            ptr_disp: 0,
            hdr_off: None,
        }
    }

    /// Symbolic pointer with synthetic concrete address.
    #[must_use]
    pub fn ptr(tag: PtrTag, disp: i64) -> Self {
        Self {
            concrete: synth_base(tag).wrapping_add(disp as u64),
            origin: SymOrigin::Ptr(tag),
            ops: Vec::new(),
            ptr_disp: disp,
            hdr_off: None,
        }
    }

    /// Primary scalar input (`Input`).
    #[must_use]
    pub fn input(concrete: u64) -> Self {
        Self {
            concrete,
            origin: SymOrigin::Input,
            ops: Vec::new(),
            ptr_disp: 0,
            hdr_off: None,
        }
    }

    /// Secondary scalar key (`Key`).
    #[must_use]
    pub fn key(concrete: u64) -> Self {
        Self {
            concrete,
            origin: SymOrigin::Key,
            ops: Vec::new(),
            ptr_disp: 0,
            hdr_off: None,
        }
    }

    /// Symbolic field load from `[base + offset]`.
    #[must_use]
    pub fn mem_load(base: PtrTag, offset: i64, width: u8, concrete: u64) -> Self {
        Self {
            concrete,
            origin: SymOrigin::MemLoad {
                base,
                offset,
                width,
            },
            ops: Vec::new(),
            ptr_disp: 0,
            hdr_off: None,
        }
    }

    /// Extracts an `AluProgram` from this value's op chain.
    #[must_use]
    pub fn to_program(&self) -> AluProgram {
        AluProgram {
            ops: self.ops.clone(),
        }
    }
}

/// Returns a well-separated synthetic 64-bit base address for each `PtrTag`.
#[must_use]
pub const fn synth_base(tag: PtrTag) -> u64 {
    match tag {
        PtrTag::MetaHdr => 0x1000_0000_0000,
        PtrTag::GlobalMeta => 0x2000_0000_0000,
        PtrTag::StartupMeta => 0x3000_0000_0000,
        PtrTag::MetaReg => 0x4000_0000_0000,
        PtrTag::CodeReg => 0x5000_0000_0000,
        PtrTag::CodeGenMod => 0x6000_0000_0000,
        PtrTag::Stack => 0x7000_0000_0000,
        PtrTag::Record => 0x8000_0000_0000,
        PtrTag::OutStruct => 0x9000_0000_0000,
        PtrTag::Table(off) => 0xA000_0000_0000u64.wrapping_add(off as u64),
    }
}

/// Maps any x86-64 GPR sub-register to its canonical 64-bit register index (`0..16`).
#[must_use]
pub fn gpr_index(reg: Register) -> Option<usize> {
    use Register as R;
    match reg {
        R::RAX | R::EAX | R::AX | R::AL | R::AH => Some(0),
        R::RCX | R::ECX | R::CX | R::CL | R::CH => Some(1),
        R::RDX | R::EDX | R::DX | R::DL | R::DH => Some(2),
        R::RBX | R::EBX | R::BX | R::BL | R::BH => Some(3),
        R::RSP | R::ESP | R::SP | R::SPL => Some(4),
        R::RBP | R::EBP | R::BP | R::BPL => Some(5),
        R::RSI | R::ESI | R::SI | R::SIL => Some(6),
        R::RDI | R::EDI | R::DI | R::DIL => Some(7),
        R::R8 | R::R8D | R::R8W | R::R8L => Some(8),
        R::R9 | R::R9D | R::R9W | R::R9L => Some(9),
        R::R10 | R::R10D | R::R10W | R::R10L => Some(10),
        R::R11 | R::R11D | R::R11W | R::R11L => Some(11),
        R::R12 | R::R12D | R::R12W | R::R12L => Some(12),
        R::R13 | R::R13D | R::R13W | R::R13L => Some(13),
        R::R14 | R::R14D | R::R14W | R::R14L => Some(14),
        R::R15 | R::R15D | R::R15W | R::R15L => Some(15),
        _ => None,
    }
}

/// Returns the bit width (8, 16, 32, or 64) of a GPR.
#[must_use]
pub fn gpr_bits(reg: Register) -> u8 {
    use Register as R;
    match reg {
        R::AL
        | R::AH
        | R::CL
        | R::CH
        | R::DL
        | R::DH
        | R::BL
        | R::BH
        | R::SPL
        | R::BPL
        | R::SIL
        | R::DIL
        | R::R8L
        | R::R9L
        | R::R10L
        | R::R11L
        | R::R12L
        | R::R13L
        | R::R14L
        | R::R15L => 8,
        R::AX
        | R::CX
        | R::DX
        | R::BX
        | R::SP
        | R::BP
        | R::SI
        | R::DI
        | R::R8W
        | R::R9W
        | R::R10W
        | R::R11W
        | R::R12W
        | R::R13W
        | R::R14W
        | R::R15W => 16,
        R::EAX
        | R::ECX
        | R::EDX
        | R::EBX
        | R::ESP
        | R::EBP
        | R::ESI
        | R::EDI
        | R::R8D
        | R::R9D
        | R::R10D
        | R::R11D
        | R::R12D
        | R::R13D
        | R::R14D
        | R::R15D => 32,
        _ => 64,
    }
}

/// Returns `true` if `reg` is a high-8-bit legacy register (`AH`, `CH`, `DH`, `BH`).
#[must_use]
pub fn is_high_byte_reg(reg: Register) -> bool {
    matches!(
        reg,
        Register::AH | Register::CH | Register::DH | Register::BH
    )
}

/// Maps `iced_x86::MemorySize` to byte width (works without `instr_info` feature).
#[must_use]
pub const fn mem_size_bytes(ms: MemorySize) -> u8 {
    use MemorySize as M;
    match ms {
        M::UInt8 | M::Int8 => 1,
        M::UInt16 | M::Int16 => 2,
        M::UInt64 | M::Int64 | M::Float64 | M::QwordOffset => 8,
        M::UInt128
        | M::Int128
        | M::Packed128_UInt8
        | M::Packed128_UInt16
        | M::Packed128_UInt32
        | M::Packed128_UInt64
        | M::Packed128_Int8
        | M::Packed128_Int16
        | M::Packed128_Int32
        | M::Packed128_Int64
        | M::Packed128_Float32
        | M::Packed128_Float64 => 16,
        _ => 4,
    }
}

/// Maps `XMM0..=XMM15` to `0..16`.
#[must_use]
pub fn xmm_index(reg: Register) -> Option<usize> {
    use Register as R;
    match reg {
        R::XMM0 => Some(0),
        R::XMM1 => Some(1),
        R::XMM2 => Some(2),
        R::XMM3 => Some(3),
        R::XMM4 => Some(4),
        R::XMM5 => Some(5),
        R::XMM6 => Some(6),
        R::XMM7 => Some(7),
        R::XMM8 => Some(8),
        R::XMM9 => Some(9),
        R::XMM10 => Some(10),
        R::XMM11 => Some(11),
        R::XMM12 => Some(12),
        R::XMM13 => Some(13),
        R::XMM14 => Some(14),
        R::XMM15 => Some(15),
        _ => None,
    }
}

/// Recorded store into `OutStruct` (e.g., `Il2CppClass`, `Il2CppImage`, `MethodInfo`).
#[derive(Debug, Clone)]
pub struct OutStore {
    /// Byte offset inside `OutStruct`.
    pub offset: i64,
    /// Value written.
    pub value: SymVal,
    /// Instruction RVA where the store occurred.
    pub ip: u64,
}

/// Recorded XMM store into `OutStruct`.
#[derive(Debug, Clone)]
pub struct OutXmmStore {
    /// Byte offset inside `OutStruct`.
    pub offset: i64,
    /// Concrete 128-bit value stored.
    pub value: u128,
    /// Instruction RVA.
    pub ip: u64,
}

/// Environment context for concrete/symbolic micro-evaluation.
#[derive(Debug)]
pub struct MicroEnv<'a> {
    /// Real `0x208`-byte `s_GlobalMetadataHeader` from `.rdata`.
    pub hdr_bytes: &'a [u8],
    /// Raw `.rdata` section bytes and virtual address (for `movdqa xmm, [rip+rdata]` loads).
    pub rdata: &'a [u8],
    /// Virtual address of `.rdata`.
    pub rdata_va: u64,
    /// Known `.data` global slots -> `PtrTag`.
    pub global_slots: HashMap<u64, PtrTag>,
}

impl MicroEnv<'_> {
    /// Reads a little-endian `u32` from `hdr_bytes` at `off`.
    #[must_use]
    pub fn read_hdr_u32(&self, off: usize) -> Option<u32> {
        let s = self.hdr_bytes.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    /// Reads 16 bytes from `.rdata` at `rva`.
    #[must_use]
    pub fn read_rdata_u128(&self, rva: u64) -> Option<u128> {
        let off = usize::try_from(rva.checked_sub(self.rdata_va)?).ok()?;
        let s = self.rdata.get(off..off + 16)?;
        let mut arr = [0u8; 16];
        arr.copy_from_slice(s);
        Some(u128::from_le_bytes(arr))
    }
}

/// Lightweight 64-bit x86-64 concrete + taint-tracked symbolic micro-evaluator.
#[derive(Debug, Clone)]
pub struct MicroVm {
    /// 16 GPRs (`RAX..R15`).
    pub regs: [SymVal; 16],
    /// 16 XMM registers (128-bit concrete).
    pub xmms: [u128; 16],
    /// Stack slots indexed by offset relative to initial `Stack` base.
    pub stack: HashMap<i64, SymVal>,
    /// Recorded stores to `PtrTag::OutStruct`.
    pub out_stores: Vec<OutStore>,
    /// Recorded XMM stores to `PtrTag::OutStruct`.
    pub out_xmm_stores: Vec<OutXmmStore>,
    /// Input-derived key programs captured automatically whenever an `Input`-derived register
    /// is combined with a `MemLoad` (e.g. LCG key `k(idx)` XORed/added/subtracted with a field).
    pub captured_keys: Vec<AluProgram>,
}

impl Default for MicroVm {
    fn default() -> Self {
        Self::new()
    }
}

impl MicroVm {
    /// Creates a fresh micro-VM with `RSP`/`RBP` initialized to `PtrTag::Stack`.
    #[must_use]
    pub fn new() -> Self {
        let mut regs = std::array::from_fn(|_| SymVal::unknown());
        regs[4] = SymVal::ptr(PtrTag::Stack, 0x1000);
        regs[5] = SymVal::ptr(PtrTag::Stack, 0x1000);
        Self {
            regs,
            xmms: [0u128; 16],
            stack: HashMap::new(),
            out_stores: Vec::new(),
            out_xmm_stores: Vec::new(),
            captured_keys: Vec::new(),
        }
    }

    /// Sets a GPR by `iced_x86::Register`.
    pub fn set_reg(&mut self, reg: Register, val: SymVal) {
        if let Some(idx) = gpr_index(reg) {
            self.regs[idx] = val;
        }
    }

    /// Reads a GPR's full `SymVal`.
    #[must_use]
    pub fn get_reg(&self, reg: Register) -> &SymVal {
        let idx = gpr_index(reg).unwrap_or(0);
        &self.regs[idx]
    }

    /// Evaluates the value of a register operand, applying sub-register masking if needed.
    #[must_use]
    pub fn read_reg_sized(&self, reg: Register) -> SymVal {
        let Some(idx) = gpr_index(reg) else {
            return SymVal::unknown();
        };
        if is_high_byte_reg(reg) {
            let v = (self.regs[idx].concrete >> 8) & 0xff;
            return SymVal::constant(v);
        }
        let mut v = self.regs[idx].clone();
        match gpr_bits(reg) {
            8 => {
                v.concrete &= 0xff;
                if matches!(
                    v.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut v.ops, AluOp::Mask8);
                }
            }
            16 => {
                v.concrete &= 0xffff;
                if matches!(
                    v.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut v.ops, AluOp::Mask16);
                }
            }
            32 => {
                v.concrete &= 0xffff_ffff;
                if matches!(
                    v.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut v.ops, AluOp::Mask32);
                }
            }
            _ => {}
        }
        v
    }

    /// Writes a value into a GPR, respecting x86-64 32-bit zero-extension semantics.
    pub fn write_reg_sized(&mut self, reg: Register, mut val: SymVal) {
        let Some(idx) = gpr_index(reg) else {
            return;
        };
        if is_high_byte_reg(reg) {
            // High byte writes in `.upx0` are always junk; leave low bits alone if unknown.
            return;
        }
        match gpr_bits(reg) {
            64 => {
                self.regs[idx] = val;
            }
            32 => {
                val.concrete &= 0xffff_ffff;
                if matches!(
                    val.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut val.ops, AluOp::Mask32);
                }
                self.regs[idx] = val;
            }
            16 => {
                val.concrete &= 0xffff;
                if matches!(
                    val.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut val.ops, AluOp::Mask16);
                }
                self.regs[idx] = val;
            }
            8 => {
                val.concrete &= 0xff;
                if matches!(
                    val.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut val.ops, AluOp::Mask8);
                }
                self.regs[idx] = val;
            }
            _ => {}
        }
    }

    /// Executes a single decoded `iced-x86` instruction against `env`.
    pub fn step(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        match ins.mnemonic() {
            Mnemonic::Mov => self.exec_mov(ins, env),
            Mnemonic::Movzx => self.exec_movzx(ins, env),
            Mnemonic::Movsx | Mnemonic::Movsxd => self.exec_movsx(ins, env),
            Mnemonic::Cdqe => {
                let mut v = self.regs[0].clone();
                v.concrete = i64::from(v.concrete as i32) as u64;
                if matches!(
                    v.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut v.ops, AluOp::SignExt32);
                }
                self.regs[0] = v;
            }
            Mnemonic::Lea => self.exec_lea(ins),
            Mnemonic::Add => self.exec_binop(ins, env, BinOp::Add),
            Mnemonic::Sub => self.exec_binop(ins, env, BinOp::Sub),
            Mnemonic::Xor => self.exec_binop(ins, env, BinOp::Xor),
            Mnemonic::And => self.exec_binop(ins, env, BinOp::And),
            Mnemonic::Or => self.exec_binop(ins, env, BinOp::Or),
            Mnemonic::Inc => self.exec_inc_dec(ins, 1),
            Mnemonic::Dec => self.exec_inc_dec(ins, -1),
            Mnemonic::Neg => self.exec_neg(ins),
            Mnemonic::Imul => self.exec_imul(ins, env),
            Mnemonic::Mul => self.exec_mul(ins),
            Mnemonic::Shl | Mnemonic::Sal => self.exec_shift(ins, ShiftKind::Shl),
            Mnemonic::Shr => self.exec_shift(ins, ShiftKind::Shr),
            Mnemonic::Sar => self.exec_shift(ins, ShiftKind::Sar),
            // XMM operations (for ParseImages & SetupMethods)
            Mnemonic::Movdqa | Mnemonic::Movdqu | Mnemonic::Movaps | Mnemonic::Movups => {
                self.exec_xmm_mov(ins, env);
            }
            Mnemonic::Movd | Mnemonic::Movq => self.exec_xmm_mov_dq(ins, env),
            Mnemonic::Pxor | Mnemonic::Xorps | Mnemonic::Xorpd => self.exec_xmm_pxor(ins),
            Mnemonic::Pshufd => self.exec_xmm_pshufd(ins),
            Mnemonic::Pshuflw => self.exec_xmm_pshuflw(ins),
            Mnemonic::Paddq => self.exec_xmm_paddq(ins, env),
            // Control flow / flags / stack ops that do not corrupt tracked values
            Mnemonic::Nop
            | Mnemonic::Cmp
            | Mnemonic::Test
            | Mnemonic::Bt
            | Mnemonic::Push
            | Mnemonic::Pop
            | Mnemonic::Clc
            | Mnemonic::Stc
            | Mnemonic::Cmc
            | Mnemonic::Cld
            | Mnemonic::Lahf
            | Mnemonic::Cwd
            | Mnemonic::Cdq
            | Mnemonic::Cqo => {}
            // Anything else (e.g. .upx0 junk like shld/shrd/btc/btr/bts/rol/ror/rcl/rcr/adc/sbb/setcc/cmovcc/bswap/xadd):
            // only mark the written destination register as unknown if it's a 32/64-bit write (ignore 8/16-bit junk writes
            // if they touch high bytes or unrelated regs, or clobber cleanly).
            _ => {
                if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                    let dst = ins.op_register(0);
                    if !is_high_byte_reg(dst) && gpr_bits(dst) >= 32 {
                        self.set_reg(dst, SymVal::unknown());
                    }
                }
            }
        }
    }

    fn resolve_mem_addr(&self, ins: &Instruction) -> Option<(PtrTag, i64)> {
        let base_reg = ins.memory_base();
        let idx_reg = ins.memory_index();
        let scale = i64::from(ins.memory_index_scale());
        let disp = ins.memory_displacement64() as i64;

        let base_val = if base_reg == Register::None {
            None
        } else {
            Some(self.get_reg(base_reg))
        };
        let idx_val = if idx_reg == Register::None {
            None
        } else {
            Some(self.get_reg(idx_reg))
        };

        // Case 1: base is a tracked Ptr
        if let Some(bv) = base_val
            && let SymOrigin::Ptr(tag) = bv.origin
        {
            let idx_part = match idx_val {
                Some(iv) if iv.origin == SymOrigin::Const => {
                    (iv.concrete as i64).wrapping_mul(scale)
                }
                // Indexed table access `[table + idx*stride + disp]`: preserve field `disp`!
                None | Some(_) => 0i64,
            };
            return Some((tag, bv.ptr_disp.wrapping_add(idx_part).wrapping_add(disp)));
        }

        // Case 2: index (with scale == 1) is a tracked Ptr (e.g. `[rbx + r12*1 + 0x28]` or `[rax + rdx*1 + 0x0]`)
        if scale == 1
            && let Some(iv) = idx_val
            && let SymOrigin::Ptr(tag) = iv.origin
        {
            let base_part = match base_val {
                Some(bv) if bv.origin == SymOrigin::Const => bv.concrete as i64,
                None | Some(_) => 0i64,
            };
            return Some((tag, iv.ptr_disp.wrapping_add(base_part).wrapping_add(disp)));
        }

        None
    }

    fn load_mem(&self, ins: &Instruction, width: u8, env: &MicroEnv<'_>) -> SymVal {
        if ins.is_ip_rel_memory_operand() {
            let target = ins.ip_rel_memory_address();
            if let Some(&tag) = env.global_slots.get(&target) {
                return SymVal::ptr(tag, 0);
            }
            return SymVal::unknown();
        }
        let Some((tag, off)) = self.resolve_mem_addr(ins) else {
            return SymVal::unknown();
        };
        match tag {
            PtrTag::MetaHdr => {
                if off >= 0
                    && let Ok(uoff) = usize::try_from(off)
                    && let Some(v) = env.read_hdr_u32(uoff)
                {
                    let mut sv = SymVal::constant(u64::from(v));
                    sv.hdr_off = Some(uoff);
                    return sv;
                }
                SymVal::unknown()
            }
            PtrTag::Stack => self
                .stack
                .get(&off)
                .cloned()
                .unwrap_or_else(SymVal::unknown),
            PtrTag::Record | PtrTag::Table(_) | PtrTag::GlobalMeta | PtrTag::StartupMeta => {
                SymVal::mem_load(tag, off, width, 0)
            }
            PtrTag::OutStruct => SymVal::mem_load(tag, off, width, 0),
            _ => SymVal::unknown(),
        }
    }

    fn read_operand(&self, ins: &Instruction, op_idx: u32, env: &MicroEnv<'_>) -> SymVal {
        match ins.op_kind(op_idx) {
            OpKind::Register => self.read_reg_sized(ins.op_register(op_idx)),
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate64
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate32to64 => SymVal::constant(ins.immediate(op_idx)),
            OpKind::Memory => {
                let width = mem_size_bytes(ins.memory_size());
                self.load_mem(ins, width, env)
            }
            _ => SymVal::unknown(),
        }
    }

    fn exec_mov(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        match (ins.op_kind(0), ins.op_kind(1)) {
            (OpKind::Register, _) => {
                let dst = ins.op_register(0);
                let src = self.read_operand(ins, 1, env);
                self.write_reg_sized(dst, src);
            }
            (OpKind::Memory, _) => {
                let val = self.read_operand(ins, 1, env);
                if let Some((tag, off)) = self.resolve_mem_addr(ins) {
                    match tag {
                        PtrTag::Stack => {
                            self.stack.insert(off, val);
                        }
                        PtrTag::OutStruct => {
                            self.out_stores.push(OutStore {
                                offset: off,
                                value: val,
                                ip: ins.ip(),
                            });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn exec_movzx(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let mut src = self.read_operand(ins, 1, env);
        let src_bytes = match ins.op_kind(1) {
            OpKind::Register => gpr_bits(ins.op_register(1)) / 8,
            OpKind::Memory => mem_size_bytes(ins.memory_size()),
            _ => 4,
        };
        match src_bytes {
            1 => {
                src.concrete &= 0xff;
                if matches!(
                    src.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut src.ops, AluOp::Mask8);
                }
            }
            2 => {
                src.concrete &= 0xffff;
                if matches!(
                    src.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut src.ops, AluOp::Mask16);
                }
            }
            _ => {}
        }
        self.write_reg_sized(dst, src);
    }

    fn exec_movsx(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let mut src = self.read_operand(ins, 1, env);
        let src_bytes = match ins.op_kind(1) {
            OpKind::Register => gpr_bits(ins.op_register(1)) / 8,
            OpKind::Memory => mem_size_bytes(ins.memory_size()),
            _ => 4,
        };
        match src_bytes {
            1 => {
                src.concrete = i64::from(src.concrete as i8) as u64;
                if matches!(
                    src.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut src.ops, AluOp::SignExt8);
                }
            }
            2 => {
                src.concrete = i64::from(src.concrete as i16) as u64;
                if matches!(
                    src.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut src.ops, AluOp::SignExt16);
                }
            }
            4 => {
                src.concrete = i64::from(src.concrete as i32) as u64;
                if matches!(
                    src.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut src.ops, AluOp::SignExt32);
                }
            }
            _ => {}
        }
        self.write_reg_sized(dst, src);
    }

    fn exec_lea(&mut self, ins: &Instruction) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let base_reg = ins.memory_base();
        let idx_reg = ins.memory_index();
        let scale = u64::from(ins.memory_index_scale());
        let disp = ins.memory_displacement64();

        // Pointer arithmetic: `[Ptr + const_or_idx + disp]`
        if let Some((tag, off)) = self.resolve_mem_addr(ins) {
            let mut ptr_val = SymVal::ptr(tag, off);
            // If combining GlobalMeta/StartupMeta with a MetaHdr-derived offset, preserve hdr_off!
            if base_reg != Register::None
                && let Some(ho) = self.get_reg(base_reg).hdr_off
            {
                ptr_val.hdr_off = Some(ho);
            }
            if idx_reg != Register::None
                && let Some(ho) = self.get_reg(idx_reg).hdr_off
            {
                ptr_val.hdr_off = Some(ho);
            }
            // Special case: `lea rcx, [r14 + rsi]` where `r14 = GlobalMeta` and `rsi` is Const(hdr_off)!
            if base_reg != Register::None && idx_reg != Register::None && scale == 1 {
                let bv = self.get_reg(base_reg);
                let iv = self.get_reg(idx_reg);
                if matches!(
                    bv.origin,
                    SymOrigin::Ptr(PtrTag::GlobalMeta | PtrTag::StartupMeta)
                ) && iv.origin == SymOrigin::Const
                {
                    let mut p = SymVal::ptr(
                        PtrTag::Table((iv.concrete as u32) as usize),
                        (disp as i64).wrapping_add(bv.ptr_disp),
                    );
                    p.hdr_off = iv.hdr_off;
                    self.write_reg_sized(dst, p);
                    return;
                }
                if matches!(
                    iv.origin,
                    SymOrigin::Ptr(PtrTag::GlobalMeta | PtrTag::StartupMeta)
                ) && bv.origin == SymOrigin::Const
                {
                    let mut p = SymVal::ptr(
                        PtrTag::Table((bv.concrete as u32) as usize),
                        (disp as i64).wrapping_add(iv.ptr_disp),
                    );
                    p.hdr_off = bv.hdr_off;
                    self.write_reg_sized(dst, p);
                    return;
                }
            }
            self.write_reg_sized(dst, ptr_val);
            return;
        }

        // Scalar arithmetic via LEA:
        // Case A: `lea dst, [base + disp]`
        if base_reg != Register::None && idx_reg == Register::None {
            let mut v = self.get_reg(base_reg).clone();
            if disp != 0 {
                v = combine_sym_imm(v, disp, BinOp::Add, gpr_bits(dst));
            }
            self.write_reg_sized(dst, v);
            return;
        }

        // Case B: `lea dst, [base + index*scale + disp]` where base and index are the SAME register
        // (e.g. `lea rdx, [rcx + rcx*4]` = `rcx * 5`)
        if base_reg != Register::None && base_reg == idx_reg {
            let mut v = self.get_reg(base_reg).clone();
            v = combine_sym_imm(v, 1 + scale, BinOp::Mul, gpr_bits(dst));
            if disp != 0 {
                v = combine_sym_imm(v, disp, BinOp::Add, gpr_bits(dst));
            }
            self.write_reg_sized(dst, v);
            return;
        }

        // Case C: `lea dst, [base + index + disp]` (scale == 1, e.g. `lea ecx, [r12 + rax]` where one is Key and one is MemLoad!)
        if base_reg != Register::None && idx_reg != Register::None && scale == 1 {
            let bv = self.get_reg(base_reg).clone();
            let iv = self.get_reg(idx_reg).clone();
            let mut combined =
                combine_two_syms(bv, iv, BinOp::Add, gpr_bits(dst), &mut self.captured_keys);
            if disp != 0 {
                combined = combine_sym_imm(combined, disp, BinOp::Add, gpr_bits(dst));
            }
            self.write_reg_sized(dst, combined);
            return;
        }

        // Case D: `lea dst, [index*scale + disp]`
        if base_reg == Register::None && idx_reg != Register::None {
            let mut v = self.get_reg(idx_reg).clone();
            if scale != 1 {
                v = combine_sym_imm(v, scale, BinOp::Mul, gpr_bits(dst));
            }
            if disp != 0 {
                v = combine_sym_imm(v, disp, BinOp::Add, gpr_bits(dst));
            }
            self.write_reg_sized(dst, v);
            return;
        }

        self.set_reg(dst, SymVal::unknown());
    }

    fn exec_binop(&mut self, ins: &Instruction, env: &MicroEnv<'_>, op: BinOp) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let bits = gpr_bits(dst);

        // Idiom: `xor reg, reg` or `sub reg, reg` => zero constant!
        if matches!(op, BinOp::Xor | BinOp::Sub)
            && ins.op_kind(1) == OpKind::Register
            && gpr_index(dst) == gpr_index(ins.op_register(1))
            && gpr_bits(dst) == gpr_bits(ins.op_register(1))
        {
            self.write_reg_sized(dst, SymVal::constant(0));
            return;
        }

        let lhs = self.read_reg_sized(dst);
        let rhs = self.read_operand(ins, 1, env);
        let res = combine_two_syms(lhs, rhs, op, bits, &mut self.captured_keys);
        self.write_reg_sized(dst, res);
    }

    fn exec_inc_dec(&mut self, ins: &Instruction, delta: i64) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let lhs = self.read_reg_sized(dst);
        let res = combine_sym_imm(lhs, delta as u64, BinOp::Add, gpr_bits(dst));
        self.write_reg_sized(dst, res);
    }

    fn exec_neg(&mut self, ins: &Instruction) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let lhs = self.read_reg_sized(dst);
        let res = combine_two_syms(
            SymVal::constant(0),
            lhs,
            BinOp::Sub,
            gpr_bits(dst),
            &mut self.captured_keys,
        );
        self.write_reg_sized(dst, res);
    }

    fn exec_imul(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let bits = gpr_bits(dst);
        let (lhs, rhs) = match ins.op_count() {
            2 => (self.read_reg_sized(dst), self.read_operand(ins, 1, env)),
            3 => (
                self.read_operand(ins, 1, env),
                self.read_operand(ins, 2, env),
            ),
            _ => return,
        };
        let res = combine_two_syms(lhs, rhs, BinOp::Mul, bits, &mut self.captured_keys);
        self.write_reg_sized(dst, res);
    }

    fn exec_mul(&mut self, ins: &Instruction) {
        // Unsigned `mul r64` -> RDX:RAX = RAX * src (used for compiler magic division!)
        if ins.op_count() != 1 || ins.op_kind(0) != OpKind::Register {
            return;
        }
        let src = self.read_reg_sized(ins.op_register(0));
        let rax = self.regs[0].clone();
        if rax.origin == SymOrigin::Const && src.origin == SymOrigin::Const {
            let prod = u128::from(rax.concrete) * u128::from(src.concrete);
            let lo = prod as u64;
            let hi = (prod >> 64) as u64;
            let mut r_lo = SymVal::constant(lo);
            let mut r_hi = SymVal::constant(hi);
            r_lo.hdr_off = rax.hdr_off.or(src.hdr_off);
            r_hi.hdr_off = rax.hdr_off.or(src.hdr_off);
            self.regs[0] = r_lo;
            self.regs[2] = r_hi;
        } else {
            self.regs[0] = SymVal::unknown();
            self.regs[2] = SymVal::unknown();
        }
    }

    fn exec_shift(&mut self, ins: &Instruction, kind: ShiftKind) {
        if ins.op_kind(0) != OpKind::Register {
            return;
        }
        let dst = ins.op_register(0);
        let bits = gpr_bits(dst);
        let cnt = match ins.op_kind(1) {
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate64 => (ins.immediate(1) & 0x3f) as u8,
            OpKind::Register => {
                let cv = self.read_reg_sized(ins.op_register(1));
                if cv.origin == SymOrigin::Const {
                    (cv.concrete & 0x3f) as u8
                } else {
                    self.set_reg(dst, SymVal::unknown());
                    return;
                }
            }
            _ => {
                self.set_reg(dst, SymVal::unknown());
                return;
            }
        };
        let mut lhs = self.read_reg_sized(dst);
        match kind {
            ShiftKind::Shl => {
                lhs.concrete = lhs.concrete.wrapping_shl(u32::from(cnt));
                if matches!(
                    lhs.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut lhs.ops, AluOp::Shl(cnt));
                }
            }
            ShiftKind::Shr => {
                if bits == 32 {
                    lhs.concrete = u64::from((lhs.concrete as u32).wrapping_shr(u32::from(cnt)));
                } else {
                    lhs.concrete = lhs.concrete.wrapping_shr(u32::from(cnt));
                }
                if matches!(
                    lhs.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut lhs.ops, AluOp::Shr(cnt));
                }
            }
            ShiftKind::Sar => {
                if bits == 32 {
                    lhs.concrete =
                        u64::from((lhs.concrete as i32).wrapping_shr(u32::from(cnt)) as u32);
                    if matches!(
                        lhs.origin,
                        SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                    ) {
                        push_op_opt(&mut lhs.ops, AluOp::Sar32(cnt));
                    }
                } else {
                    lhs.concrete = (lhs.concrete as i64).wrapping_shr(u32::from(cnt)) as u64;
                    if matches!(
                        lhs.origin,
                        SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                    ) {
                        push_op_opt(&mut lhs.ops, AluOp::Sar64(cnt));
                    }
                }
            }
        }
        self.write_reg_sized(dst, lhs);
    }

    fn exec_xmm_mov(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        if ins.op_kind(0) == OpKind::Register
            && let Some(dst) = xmm_index(ins.op_register(0))
        {
            match ins.op_kind(1) {
                OpKind::Register => {
                    if let Some(src) = xmm_index(ins.op_register(1)) {
                        self.xmms[dst] = self.xmms[src];
                    }
                }
                OpKind::Memory => {
                    if ins.is_ip_rel_memory_operand()
                        && let Some(v) = env.read_rdata_u128(ins.ip_rel_memory_address())
                    {
                        self.xmms[dst] = v;
                    } else {
                        self.xmms[dst] = 0;
                    }
                }
                _ => {}
            }
        }
    }

    fn exec_xmm_mov_dq(&mut self, ins: &Instruction, _env: &MicroEnv<'_>) {
        if ins.op_kind(0) == OpKind::Register
            && let Some(dst) = xmm_index(ins.op_register(0))
        {
            match ins.op_kind(1) {
                OpKind::Register => {
                    if let Some(src) = xmm_index(ins.op_register(1)) {
                        self.xmms[dst] = self.xmms[src] & 0xffff_ffff_ffff_ffff;
                    } else {
                        let v = self.read_reg_sized(ins.op_register(1));
                        self.xmms[dst] = u128::from(v.concrete);
                    }
                }
                OpKind::Memory => {
                    self.xmms[dst] = 0;
                }
                _ => {}
            }
        } else if ins.op_kind(0) == OpKind::Memory
            && ins.op_kind(1) == OpKind::Register
            && let Some(src) = xmm_index(ins.op_register(1))
            && let Some((PtrTag::OutStruct, off)) = self.resolve_mem_addr(ins)
        {
            self.out_xmm_stores.push(OutXmmStore {
                offset: off,
                value: self.xmms[src],
                ip: ins.ip(),
            });
        }
    }

    fn exec_xmm_pxor(&mut self, ins: &Instruction) {
        if ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
            && let (Some(d), Some(s)) =
                (xmm_index(ins.op_register(0)), xmm_index(ins.op_register(1)))
        {
            self.xmms[d] ^= self.xmms[s];
        }
    }

    fn exec_xmm_pshufd(&mut self, ins: &Instruction) {
        if ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
            && let (Some(d), Some(s)) =
                (xmm_index(ins.op_register(0)), xmm_index(ins.op_register(1)))
        {
            let imm = ins.immediate(2) as u8;
            let src = self.xmms[s];
            let dwords = [
                src as u32,
                (src >> 32) as u32,
                (src >> 64) as u32,
                (src >> 96) as u32,
            ];
            let mut out = 0u128;
            for lane in 0..4 {
                let sel = usize::from((imm >> (lane * 2)) & 3);
                out |= u128::from(dwords[sel]) << (lane * 32);
            }
            self.xmms[d] = out;
        }
    }

    fn exec_xmm_pshuflw(&mut self, ins: &Instruction) {
        if ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
            && let (Some(d), Some(s)) =
                (xmm_index(ins.op_register(0)), xmm_index(ins.op_register(1)))
        {
            let imm = ins.immediate(2) as u8;
            let src = self.xmms[s];
            let words = [
                src as u16,
                (src >> 16) as u16,
                (src >> 32) as u16,
                (src >> 48) as u16,
            ];
            let mut lo = 0u64;
            for lane in 0..4 {
                let sel = usize::from((imm >> (lane * 2)) & 3);
                lo |= u64::from(words[sel]) << (lane * 16);
            }
            self.xmms[d] = (src & !0xffff_ffff_ffff_ffffu128) | u128::from(lo);
        }
    }

    fn exec_xmm_paddq(&mut self, ins: &Instruction, env: &MicroEnv<'_>) {
        if ins.op_kind(0) == OpKind::Register
            && let Some(d) = xmm_index(ins.op_register(0))
        {
            let rhs = match ins.op_kind(1) {
                OpKind::Register => xmm_index(ins.op_register(1)).map(|s| self.xmms[s]),
                OpKind::Memory if ins.is_ip_rel_memory_operand() => {
                    env.read_rdata_u128(ins.ip_rel_memory_address())
                }
                _ => None,
            };
            if let Some(r) = rhs {
                let lo = (self.xmms[d] as u64).wrapping_add(r as u64);
                let hi = ((self.xmms[d] >> 64) as u64).wrapping_add((r >> 64) as u64);
                self.xmms[d] = u128::from(lo) | (u128::from(hi) << 64);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Xor,
    And,
    Or,
    Mul,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShiftKind {
    Shl,
    Shr,
    Sar,
}

fn push_op_opt(ops: &mut Vec<AluOp>, op: AluOp) {
    // Avoid redundant consecutive identical masks.
    if ops.last() == Some(&op) && matches!(op, AluOp::Mask8 | AluOp::Mask16 | AluOp::Mask32) {
        return;
    }
    ops.push(op);
}

fn combine_sym_imm(mut v: SymVal, imm: u64, op: BinOp, bits: u8) -> SymVal {
    let imm_masked = match bits {
        8 => imm & 0xff,
        16 => imm & 0xffff,
        32 => imm & 0xffff_ffff,
        _ => imm,
    };
    v.concrete = match op {
        BinOp::Add => v.concrete.wrapping_add(imm_masked),
        BinOp::Sub => v.concrete.wrapping_sub(imm_masked),
        BinOp::Xor => v.concrete ^ imm_masked,
        BinOp::And => v.concrete & imm_masked,
        BinOp::Or => v.concrete | imm_masked,
        BinOp::Mul => v.concrete.wrapping_mul(imm_masked),
    };
    match &v.origin {
        SymOrigin::Const => {}
        SymOrigin::Ptr(tag) if op == BinOp::Add => {
            v.ptr_disp = v.ptr_disp.wrapping_add(imm as i64);
            v.concrete = synth_base(*tag).wrapping_add(v.ptr_disp as u64);
        }
        SymOrigin::Ptr(tag) if op == BinOp::Sub => {
            v.ptr_disp = v.ptr_disp.wrapping_sub(imm as i64);
            v.concrete = synth_base(*tag).wrapping_add(v.ptr_disp as u64);
        }
        SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. } => {
            let alu = match op {
                BinOp::Add => AluOp::AddImm(imm_masked),
                BinOp::Sub => AluOp::SubImm(imm_masked),
                BinOp::Xor => AluOp::XorImm(imm_masked),
                BinOp::And => AluOp::AndImm(imm_masked),
                BinOp::Mul => AluOp::MulImm(imm_masked),
                BinOp::Or => {
                    return SymVal::unknown();
                }
            };
            push_op_opt(&mut v.ops, alu);
        }
        _ => {
            return SymVal::unknown();
        }
    }
    v
}

#[allow(clippy::too_many_lines)]
fn combine_two_syms(
    lhs: SymVal,
    rhs: SymVal,
    op: BinOp,
    bits: u8,
    captured_keys: &mut Vec<AluProgram>,
) -> SymVal {
    // 1. Both Const
    if lhs.origin == SymOrigin::Const && rhs.origin == SymOrigin::Const {
        let mut out = combine_sym_imm(lhs, rhs.concrete, op, bits);
        out.hdr_off = out.hdr_off.or(rhs.hdr_off);
        return out;
    }

    // 2. Pointer + Const offset (e.g. `GlobalMeta + decoded_hdr_off` -> `Table(decoded_hdr_off)`)
    if op == BinOp::Add {
        if let SymOrigin::Ptr(tag) = lhs.origin
            && rhs.origin == SymOrigin::Const
        {
            if matches!(tag, PtrTag::GlobalMeta | PtrTag::StartupMeta) && rhs.hdr_off.is_some() {
                let mut p =
                    SymVal::ptr(PtrTag::Table((rhs.concrete as u32) as usize), lhs.ptr_disp);
                p.hdr_off = rhs.hdr_off;
                return p;
            }
            let mut out = lhs;
            out.ptr_disp = out.ptr_disp.wrapping_add(rhs.concrete as i64);
            out.concrete = synth_base(tag).wrapping_add(out.ptr_disp as u64);
            out.hdr_off = out.hdr_off.or(rhs.hdr_off);
            return out;
        }
        if let SymOrigin::Ptr(tag) = rhs.origin
            && lhs.origin == SymOrigin::Const
        {
            if matches!(tag, PtrTag::GlobalMeta | PtrTag::StartupMeta) && lhs.hdr_off.is_some() {
                let mut p =
                    SymVal::ptr(PtrTag::Table((lhs.concrete as u32) as usize), rhs.ptr_disp);
                p.hdr_off = lhs.hdr_off;
                return p;
            }
            let mut out = rhs;
            out.ptr_disp = out.ptr_disp.wrapping_add(lhs.concrete as i64);
            out.concrete = synth_base(tag).wrapping_add(out.ptr_disp as u64);
            out.hdr_off = out.hdr_off.or(lhs.hdr_off);
            return out;
        }
        // `Ptr + non-const index`: keep Ptr tag (e.g. `add r12, r11` where `r12` is Table and `r11` is `idx*26`)
        if matches!(lhs.origin, SymOrigin::Ptr(_)) {
            return lhs;
        }
        if matches!(rhs.origin, SymOrigin::Ptr(_)) {
            return rhs;
        }
    }

    // 3. One side Const
    if rhs.origin == SymOrigin::Const {
        return combine_sym_imm(lhs, rhs.concrete, op, bits);
    }
    if lhs.origin == SymOrigin::Const {
        match op {
            BinOp::Add | BinOp::Xor | BinOp::And | BinOp::Mul => {
                return combine_sym_imm(rhs, lhs.concrete, op, bits);
            }
            BinOp::Sub => {
                let mut out = rhs;
                out.concrete = lhs.concrete.wrapping_sub(out.concrete);
                if matches!(
                    out.origin,
                    SymOrigin::Input | SymOrigin::Key | SymOrigin::MemLoad { .. }
                ) {
                    push_op_opt(&mut out.ops, AluOp::SubFromImm(lhs.concrete));
                    return out;
                }
                return SymVal::unknown();
            }
            BinOp::Or => return SymVal::unknown(),
        }
    }

    // 4. Combining a MemLoad with Key OR Input-derived LCG key (either order!)
    if matches!(lhs.origin, SymOrigin::MemLoad { .. })
        && matches!(rhs.origin, SymOrigin::Key | SymOrigin::Input)
    {
        if rhs.origin == SymOrigin::Input && !rhs.ops.is_empty() {
            let prog = rhs.to_program();
            if !captured_keys.contains(&prog) {
                captured_keys.push(prog);
            }
        }
        let mut out = lhs;
        let alu = match op {
            BinOp::Add => {
                out.concrete = out.concrete.wrapping_add(rhs.concrete);
                AluOp::AddKey
            }
            BinOp::Sub => {
                out.concrete = out.concrete.wrapping_sub(rhs.concrete);
                AluOp::SubKey
            }
            BinOp::Xor => {
                out.concrete ^= rhs.concrete;
                AluOp::XorKey
            }
            _ => return SymVal::unknown(),
        };
        push_op_opt(&mut out.ops, alu);
        return out;
    }
    if matches!(lhs.origin, SymOrigin::Key | SymOrigin::Input)
        && matches!(rhs.origin, SymOrigin::MemLoad { .. })
    {
        let lhs_is_input = lhs.origin == SymOrigin::Input;
        if lhs_is_input && !lhs.ops.is_empty() {
            let prog = lhs.to_program();
            if !captured_keys.contains(&prog) {
                captured_keys.push(prog);
            }
        }
        let mut out = rhs;
        let alu = match op {
            BinOp::Add => {
                out.concrete = lhs.concrete.wrapping_add(out.concrete);
                AluOp::AddKey
            }
            BinOp::Xor => {
                out.concrete ^= lhs.concrete;
                AluOp::XorKey
            }
            BinOp::Sub => {
                out.concrete = lhs.concrete.wrapping_sub(out.concrete);
                AluOp::SubFromKey
            }
            _ => return SymVal::unknown(),
        };
        push_op_opt(&mut out.ops, alu);
        // Apply any trailing imm ops that had been pre-applied to Key (only if Key, not Input LCG):
        if !lhs_is_input && matches!(op, BinOp::Add | BinOp::Xor) {
            for &kop in &lhs.ops {
                match (op, kop) {
                    (BinOp::Xor, AluOp::XorImm(c)) => push_op_opt(&mut out.ops, AluOp::XorImm(c)),
                    (BinOp::Add, AluOp::AddImm(c)) => push_op_opt(&mut out.ops, AluOp::AddImm(c)),
                    (BinOp::Add, AluOp::SubImm(c)) => push_op_opt(&mut out.ops, AluOp::SubImm(c)),
                    _ => {}
                }
            }
        }
        return out;
    }

    // 5. Same symbolic `Input` combined with itself (e.g. `add rdx, rcx` in `idx * 26` or `sub rdx, rax` in `idx * 14`)
    // Not needed for LCG key programs (which use imul/add/xor/shr with constants), so fall back cleanly:
    SymVal::unknown()
}
