//! An independent concrete interpreter for Thumb / Thumb-2 (ARMv6-M and the integer part of
//! ARMv7-M / ARMv8-M Mainline), written from the architecture's instruction descriptions.
//!
//! It deliberately shares nothing with `cverif::thumb`: it decodes raw encodings itself and
//! computes on plain integers.  The red-team tests use it as the reference against which the
//! symbolic executor and the verdicts of the verifier are checked.

#![allow(dead_code, clippy::needless_range_loop)]

use std::collections::HashMap;

/// Byte-addressed memory.
pub trait Bus {
    fn read8(&mut self, addr: u32) -> u8;
    fn write8(&mut self, addr: u32, val: u8);

    fn read(&mut self, addr: u32, size: u32) -> u32 {
        (0..size).fold(0, |v, i| v | (self.read8(addr.wrapping_add(i)) as u32) << (8 * i))
    }

    fn write(&mut self, addr: u32, size: u32, val: u32) {
        for i in 0..size {
            self.write8(addr.wrapping_add(i), (val >> (8 * i)) as u8);
        }
    }
}

/// Memory whose every byte has a defined pseudo-random initial value, overlaid with images and writes.
pub struct SparseMem {
    pub seed: u64,
    /// Loaded segments: (address, bytes).
    pub image: Vec<(u32, Vec<u8>)>,
    pub written: HashMap<u32, u8>,
    /// Initial values that were read before being written: address -> byte.
    pub initial_reads: HashMap<u32, u8>,
}

impl SparseMem {
    pub fn new(seed: u64) -> SparseMem {
        SparseMem {
            seed,
            image: Vec::new(),
            written: HashMap::new(),
            initial_reads: HashMap::new(),
        }
    }

    pub fn initial(&self, addr: u32) -> u8 {
        for (base, data) in &self.image {
            if addr >= *base && ((addr - *base) as usize) < data.len() {
                return data[(addr - *base) as usize];
            }
        }
        let mut x = self.seed ^ (addr as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 29;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 32;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        (x >> 40) as u8
    }
}

impl Bus for SparseMem {
    fn read8(&mut self, addr: u32) -> u8 {
        if let Some(&v) = self.written.get(&addr) {
            return v;
        }
        let v = self.initial(addr);
        self.initial_reads.insert(addr, v);
        v
    }

    fn write8(&mut self, addr: u32, val: u8) {
        self.written.insert(addr, val);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Permanently undefined instruction (what `__builtin_trap` compiles to).
    Udf,
    /// An instruction whose effect is on the system, not on the state modelled here (BKPT,
    /// SVC, CPS, WFI, WFE, SEV, YIELD, barriers, MRS, MSR): its name as an assembler writes
    /// it, without register operands.  The instruction has not been executed.
    Event(String),
    /// An encoding this interpreter does not implement.
    Unsupported(u32),
    /// An encoding whose behaviour the architecture leaves unpredictable.
    Unpredictable(u32),
    /// Interworking branch to an address with bit 0 clear (a fault on M-profile cores).
    ArmState(u32),
    /// LDM / STM / PUSH / POP / LDRD / STRD at an address that is not word-aligned: these
    /// always fault (ARMv7-M A3.2.1), whatever CCR.UNALIGN_TRP says.
    Unaligned(u32),
}

#[derive(Clone, Debug)]
pub struct Cpu {
    /// r0-r14; index 15 is unused (see `pc`).
    pub r: [u32; 16],
    /// Address of the next instruction to execute.
    pub pc: u32,
    pub n: bool,
    pub z: bool,
    pub c: bool,
    pub v: bool,
    /// The APSR's GE flags (bits 19:16), bit `i` of lane byte `i`.
    pub ge: u8,
    pub it: u8,
    /// The local exclusive monitor: the address and size the last LDREX marked.
    pub excl: Option<(u32, u32)>,
}

fn add_with_carry(x: u32, y: u32, cin: bool) -> (u32, bool, bool) {
    let usum = x as u64 + y as u64 + cin as u64;
    let ssum = x as i32 as i64 + y as i32 as i64 + cin as i64;
    let r = usum as u32;
    (r, usum != r as u64, ssum != r as i32 as i64)
}

/// Shift types: 0 LSL, 1 LSR, 2 ASR, 3 ROR, 4 RRX.  `amount` > 0 except for RRX.
fn shift_c(value: u32, ty: u32, amount: u32, cin: bool) -> (u32, bool) {
    if amount == 0 && ty != 4 {
        return (value, cin);
    }
    match ty {
        0 => {
            if amount > 32 {
                (0, false)
            } else if amount == 32 {
                (0, value & 1 != 0)
            } else {
                (value << amount, (value >> (32 - amount)) & 1 != 0)
            }
        }
        1 => {
            if amount > 32 {
                (0, false)
            } else if amount == 32 {
                (0, value >> 31 != 0)
            } else {
                (value >> amount, (value >> (amount - 1)) & 1 != 0)
            }
        }
        2 => {
            if amount >= 32 {
                (((value as i32) >> 31) as u32, value >> 31 != 0)
            } else {
                (((value as i32) >> amount) as u32, (value >> (amount - 1)) & 1 != 0)
            }
        }
        3 => {
            let m = amount % 32;
            let r = value.rotate_right(m);
            (r, r >> 31 != 0)
        }
        _ => ((value >> 1) | (cin as u32) << 31, value & 1 != 0),
    }
}

/// DecodeImmShift: (type, amount) from the 2-bit type and 5-bit immediate.
fn imm_shift(ty: u32, imm5: u32) -> (u32, u32) {
    match ty {
        0 => (0, imm5),
        1 => (1, if imm5 == 0 { 32 } else { imm5 }),
        2 => (2, if imm5 == 0 { 32 } else { imm5 }),
        _ => {
            if imm5 == 0 {
                (4, 1)
            } else {
                (3, imm5)
            }
        }
    }
}

fn expand_imm_c(imm12: u32, cin: bool) -> (u32, bool) {
    if imm12 >> 10 == 0 {
        let b = imm12 & 0xff;
        let v = match (imm12 >> 8) & 3 {
            0 => b,
            1 => b << 16 | b,
            2 => b << 24 | b << 8,
            _ => b << 24 | b << 16 | b << 8 | b,
        };
        (v, cin)
    } else {
        let unrot = 0x80 | (imm12 & 0x7f);
        let r = unrot.rotate_right(imm12 >> 7);
        (r, r >> 31 != 0)
    }
}

fn sext(v: u32, bits: u32) -> u32 {
    (((v << (32 - bits)) as i32) >> (32 - bits)) as u32
}

type Res = Result<(), Stop>;

impl Cpu {
    pub fn new() -> Cpu {
        Cpu {
            r: [0; 16],
            pc: 0,
            n: false,
            z: false,
            c: false,
            v: false,
            ge: 0,
            it: 0,
            excl: None,
        }
    }

    fn cond(&self, c: u32) -> bool {
        let r = match c >> 1 {
            0 => self.z,
            1 => self.c,
            2 => self.n,
            3 => self.v,
            4 => self.c && !self.z,
            5 => self.n == self.v,
            6 => self.n == self.v && !self.z,
            _ => true,
        };
        if c & 1 == 1 && c != 15 { !r } else { r }
    }

    fn nz(&mut self, r: u32) {
        self.n = r >> 31 != 0;
        self.z = r == 0;
    }

    /// Value of register `i` as an operand (r15 reads as the instruction address + 4).
    fn reg(&self, i: u32, at: u32) -> u32 {
        if i == 15 {
            at.wrapping_add(4)
        } else {
            self.r[i as usize]
        }
    }

    fn bx(&mut self, target: u32) -> Res {
        if target & 1 == 0 {
            return Err(Stop::ArmState(target));
        }
        self.pc = target & !1;
        Ok(())
    }

    /// Execute one instruction.
    pub fn step(&mut self, bus: &mut dyn Bus) -> Res {
        let at = self.pc;
        let hw1 = bus.read(at, 2);
        let wide = hw1 >> 11 >= 0b11101;
        let len = if wide { 4 } else { 2 };
        let in_it = self.it & 0xf != 0;
        let mid_block = in_it && self.it & 0xf != 0x8;
        let mut run = true;
        if in_it {
            run = self.cond((self.it >> 4) as u32);
            self.it = if self.it & 7 == 0 {
                0
            } else {
                (self.it & 0xe0) | ((self.it << 1) & 0x1f)
            };
        }
        self.pc = at.wrapping_add(len);
        if !run {
            return Ok(());
        }
        let sp = self.r[13];
        let res = if wide {
            let hw2 = bus.read(at.wrapping_add(2), 2);
            self.exec32(bus, at, hw1, hw2)
        } else {
            self.exec16(bus, at, hw1, in_it)
        };
        // Bits [1:0] of SP are SBZP: writing a non-zero value to them is UNPREDICTABLE
        // (ARMv7-M A5.1.3).
        // A branch inside an IT block must be its last instruction (`if InITBlock() &&
        // !LastInITBlock() then UNPREDICTABLE` in the descriptions of B, BX, BL, POP, LDM, ...).
        if res.is_ok() && (self.r[13] & 3 != 0 && self.r[13] != sp || mid_block && self.pc != at.wrapping_add(len)) {
            let enc = if wide {
                hw1 << 16 | bus.read(at.wrapping_add(2), 2)
            } else {
                hw1
            };
            return Err(Stop::Unpredictable(enc));
        }
        res
    }

    fn exec16(&mut self, bus: &mut dyn Bus, at: u32, w: u32, in_it: bool) -> Res {
        let setflags = !in_it;
        let rd3 = w & 7;
        let rn3 = (w >> 3) & 7;
        let rm3 = (w >> 6) & 7;
        match w >> 11 {
            0b00000..=0b00010 => {
                // LSL / LSR / ASR by immediate (MOVS when LSL #0)
                let (ty, n) = imm_shift(w >> 11, (w >> 6) & 31);
                let (r, c) = shift_c(self.r[rn3 as usize], ty, n, self.c);
                self.r[rd3 as usize] = r;
                if setflags {
                    self.nz(r);
                    self.c = c;
                }
            }
            0b00011 => {
                let x = self.r[rn3 as usize];
                let y = if w & 0x400 != 0 { rm3 } else { self.r[rm3 as usize] };
                let (r, c, v) = if w & 0x200 != 0 {
                    add_with_carry(x, !y, true)
                } else {
                    add_with_carry(x, y, false)
                };
                self.r[rd3 as usize] = r;
                if setflags {
                    self.nz(r);
                    self.c = c;
                    self.v = v;
                }
            }
            0b00100..=0b00111 => {
                let rdn = ((w >> 8) & 7) as usize;
                let imm = w & 0xff;
                match (w >> 11) & 3 {
                    0 => {
                        self.r[rdn] = imm;
                        if setflags {
                            self.nz(imm);
                        }
                    }
                    1 => {
                        let (r, c, v) = add_with_carry(self.r[rdn], !imm, true);
                        self.nz(r);
                        self.c = c;
                        self.v = v;
                    }
                    op => {
                        let (r, c, v) = if op == 2 {
                            add_with_carry(self.r[rdn], imm, false)
                        } else {
                            add_with_carry(self.r[rdn], !imm, true)
                        };
                        self.r[rdn] = r;
                        if setflags {
                            self.nz(r);
                            self.c = c;
                            self.v = v;
                        }
                    }
                }
            }
            0b01000 if w & 0x400 == 0 => {
                let rdn = rd3 as usize;
                let x = self.r[rdn];
                let y = self.r[rn3 as usize];
                let op = (w >> 6) & 15;
                let logical = |cpu: &mut Cpu, r: u32, write: bool| {
                    if write {
                        cpu.r[rdn] = r;
                    }
                    if setflags || !write {
                        cpu.nz(r);
                    }
                };
                let arith = |cpu: &mut Cpu, t: (u32, bool, bool), write: bool| {
                    if write {
                        cpu.r[rdn] = t.0;
                    }
                    if setflags || !write {
                        cpu.nz(t.0);
                        cpu.c = t.1;
                        cpu.v = t.2;
                    }
                };
                match op {
                    0 => logical(self, x & y, true),
                    1 => logical(self, x ^ y, true),
                    2..=4 | 7 => {
                        let ty = match op {
                            2 => 0,
                            3 => 1,
                            4 => 2,
                            _ => 3,
                        };
                        let (r, c) = shift_c(x, ty, y & 0xff, self.c);
                        self.r[rdn] = r;
                        if setflags {
                            self.nz(r);
                            self.c = c;
                        }
                    }
                    5 => arith(self, add_with_carry(x, y, self.c), true),
                    6 => arith(self, add_with_carry(x, !y, self.c), true),
                    8 => logical(self, x & y, false),
                    9 => arith(self, add_with_carry(!y, 0, true), true),
                    10 => arith(self, add_with_carry(x, !y, true), false),
                    11 => arith(self, add_with_carry(x, y, false), false),
                    12 => logical(self, x | y, true),
                    13 => logical(self, x.wrapping_mul(y), true),
                    14 => logical(self, x & !y, true),
                    _ => logical(self, !y, true),
                }
            }
            0b01000 => {
                let rm = (w >> 3) & 15;
                let rdn = (w & 7) | ((w >> 4) & 8);
                match (w >> 8) & 3 {
                    0 => {
                        let r = self.reg(rdn, at).wrapping_add(self.reg(rm, at));
                        if rdn == 15 {
                            self.pc = r & !1;
                        } else {
                            self.r[rdn as usize] = r;
                        }
                    }
                    1 => {
                        if rdn == 15 || rm == 15 {
                            return Err(Stop::Unpredictable(w));
                        }
                        let (r, c, v) = add_with_carry(self.r[rdn as usize], !self.r[rm as usize], true);
                        self.nz(r);
                        self.c = c;
                        self.v = v;
                    }
                    2 => {
                        let r = self.reg(rm, at);
                        if rdn == 15 {
                            self.pc = r & !1;
                        } else {
                            self.r[rdn as usize] = r;
                        }
                    }
                    _ => {
                        if rm == 15 || w & 7 != 0 {
                            return Err(Stop::Unpredictable(w));
                        }
                        let target = self.r[rm as usize];
                        if w & 0x80 != 0 {
                            self.r[14] = at.wrapping_add(2) | 1;
                        }
                        self.bx(target)?;
                    }
                }
            }
            0b01001 => {
                let base = at.wrapping_add(4) & !3;
                self.r[((w >> 8) & 7) as usize] = bus.read(base.wrapping_add((w & 0xff) * 4), 4);
            }
            0b01010 | 0b01011 => {
                let addr = self.r[rn3 as usize].wrapping_add(self.r[rm3 as usize]);
                let t = rd3 as usize;
                match (w >> 9) & 7 {
                    0 => bus.write(addr, 4, self.r[t]),
                    1 => bus.write(addr, 2, self.r[t]),
                    2 => bus.write(addr, 1, self.r[t]),
                    3 => self.r[t] = sext(bus.read(addr, 1), 8),
                    4 => self.r[t] = bus.read(addr, 4),
                    5 => self.r[t] = bus.read(addr, 2),
                    6 => self.r[t] = bus.read(addr, 1),
                    _ => self.r[t] = sext(bus.read(addr, 2), 16),
                }
            }
            0b01100..=0b10001 => {
                let imm5 = (w >> 6) & 31;
                let (size, load) = match w >> 11 {
                    0b01100 => (4, false),
                    0b01101 => (4, true),
                    0b01110 => (1, false),
                    0b01111 => (1, true),
                    0b10000 => (2, false),
                    _ => (2, true),
                };
                let addr = self.r[rn3 as usize].wrapping_add(imm5 * size);
                if load {
                    self.r[rd3 as usize] = bus.read(addr, size);
                } else {
                    bus.write(addr, size, self.r[rd3 as usize]);
                }
            }
            0b10010 | 0b10011 => {
                let t = ((w >> 8) & 7) as usize;
                let addr = self.r[13].wrapping_add((w & 0xff) * 4);
                if w & 0x800 != 0 {
                    self.r[t] = bus.read(addr, 4);
                } else {
                    bus.write(addr, 4, self.r[t]);
                }
            }
            0b10100 => self.r[((w >> 8) & 7) as usize] = (at.wrapping_add(4) & !3).wrapping_add((w & 0xff) * 4),
            0b10101 => self.r[((w >> 8) & 7) as usize] = self.r[13].wrapping_add((w & 0xff) * 4),
            0b10110 | 0b10111 => return self.misc16(bus, at, w),
            0b11000 => {
                // STMIA Rn!, {list}
                let n = ((w >> 8) & 7) as usize;
                let list = w & 0xff;
                if list == 0 {
                    return Err(Stop::Unpredictable(w));
                }
                let mut addr = self.r[n];
                if addr & 3 != 0 {
                    return Err(Stop::Unaligned(addr));
                }
                for i in 0..8 {
                    if list >> i & 1 != 0 {
                        if i == n && list & ((1 << i) - 1) != 0 {
                            return Err(Stop::Unpredictable(w));
                        }
                        bus.write(addr, 4, self.r[i]);
                        addr = addr.wrapping_add(4);
                    }
                }
                self.r[n] = addr;
            }
            0b11001 => {
                let n = ((w >> 8) & 7) as usize;
                let list = w & 0xff;
                if list == 0 {
                    return Err(Stop::Unpredictable(w));
                }
                let mut addr = self.r[n];
                if addr & 3 != 0 {
                    return Err(Stop::Unaligned(addr));
                }
                for i in 0..8 {
                    if list >> i & 1 != 0 {
                        self.r[i] = bus.read(addr, 4);
                        addr = addr.wrapping_add(4);
                    }
                }
                if list >> n & 1 == 0 {
                    self.r[n] = addr;
                }
            }
            0b11010 | 0b11011 => {
                let c = (w >> 8) & 15;
                match c {
                    14 => return Err(Stop::Udf),
                    15 => return Err(Stop::Event(format!("svc {}", w & 0xff))),
                    _ => {
                        if in_it {
                            return Err(Stop::Unpredictable(w));
                        }
                        if self.cond(c) {
                            self.pc = at.wrapping_add(4).wrapping_add(sext((w & 0xff) << 1, 9));
                        }
                    }
                }
            }
            0b11100 => self.pc = at.wrapping_add(4).wrapping_add(sext((w & 0x7ff) << 1, 12)),
            _ => return Err(Stop::Unsupported(w)),
        }
        Ok(())
    }

    fn misc16(&mut self, bus: &mut dyn Bus, at: u32, w: u32) -> Res {
        match (w >> 8) & 15 {
            0 => {
                let imm = (w & 0x7f) * 4;
                self.r[13] = if w & 0x80 != 0 {
                    self.r[13].wrapping_sub(imm)
                } else {
                    self.r[13].wrapping_add(imm)
                };
            }
            1 | 3 | 9 | 11 => {
                // CBZ / CBNZ
                let nonzero = w & 0x800 != 0;
                let imm = ((w >> 9) & 1) << 6 | ((w >> 3) & 31) << 1;
                if (self.r[(w & 7) as usize] == 0) != nonzero {
                    self.pc = at.wrapping_add(4).wrapping_add(imm);
                }
            }
            2 => {
                let v = self.r[((w >> 3) & 7) as usize];
                self.r[(w & 7) as usize] = match (w >> 6) & 3 {
                    0 => sext(v & 0xffff, 16),
                    1 => sext(v & 0xff, 8),
                    2 => v & 0xffff,
                    _ => v & 0xff,
                };
            }
            4 | 5 => {
                let list = (w & 0xff) | ((w >> 8) & 1) << 14;
                if list == 0 {
                    return Err(Stop::Unpredictable(w));
                }
                let mut addr = self.r[13].wrapping_sub(4 * list.count_ones());
                self.r[13] = addr;
                for i in 0..15 {
                    if list >> i & 1 != 0 {
                        bus.write(addr, 4, self.r[i]);
                        addr = addr.wrapping_add(4);
                    }
                }
            }
            10 => {
                let v = self.r[((w >> 3) & 7) as usize];
                self.r[(w & 7) as usize] = match (w >> 6) & 3 {
                    0 => v.swap_bytes(),
                    1 => (v >> 8 & 0x00ff_00ff) | (v << 8 & 0xff00_ff00),
                    3 => sext((v & 0xff) << 8 | (v >> 8 & 0xff), 16),
                    _ => return Err(Stop::Unsupported(w)),
                };
            }
            12 | 13 => {
                let list = (w & 0xff) | ((w >> 8) & 1) << 15;
                if list == 0 {
                    return Err(Stop::Unpredictable(w));
                }
                let mut addr = self.r[13];
                self.r[13] = addr.wrapping_add(4 * list.count_ones());
                for i in 0..8 {
                    if list >> i & 1 != 0 {
                        self.r[i] = bus.read(addr, 4);
                        addr = addr.wrapping_add(4);
                    }
                }
                if list >> 15 != 0 {
                    let t = bus.read(addr, 4);
                    self.bx(t)?;
                }
            }
            6 if w & 0xffe0 == 0xb660 => {
                // CPS: outside IT blocks, with at least one of I and F and the two
                // should-be-zero bits clear.
                if self.it & 0xf != 0 || w & 3 == 0 || w & 0xc != 0 {
                    return Err(Stop::Unpredictable(w));
                }
                let (dis, i, f) = (w & 0x10 != 0, w & 2 != 0, w & 1 != 0);
                return Err(Stop::Event(format!(
                    "cps{} {}{}",
                    if dis { "id" } else { "ie" },
                    if i { "i" } else { "" },
                    if f { "f" } else { "" }
                )));
            }
            14 => return Err(Stop::Event(format!("bkpt {}", w & 0xff))),
            15 => {
                if w & 15 != 0 {
                    if self.it & 0xf != 0 {
                        return Err(Stop::Unpredictable(w));
                    }
                    self.it = (w & 0xff) as u8;
                } else {
                    match (w >> 4) & 15 {
                        0 => {} // NOP
                        1 => return Err(Stop::Event("yield".into())),
                        2 => return Err(Stop::Event("wfe".into())),
                        3 => return Err(Stop::Event("wfi".into())),
                        4 => return Err(Stop::Event("sev".into())),
                        _ => return Err(Stop::Unsupported(w)),
                    }
                }
            }
            _ => return Err(Stop::Unsupported(w)),
        }
        Ok(())
    }

    /// The data-processing operations shared by the register and immediate forms.
    /// `op` is the 4-bit opcode; `y`/`shc` are the second operand and the shifter carry-out.
    #[allow(clippy::too_many_arguments)]
    fn dp32(&mut self, enc: u32, at: u32, op: u32, s: bool, rn: u32, rd: u32, y: u32, shc: bool) -> Res {
        let x = if rn == 15 { 0 } else { self.r[rn as usize] };
        let test = rd == 15 && s;
        if rd == 15 && !s {
            return Err(Stop::Unpredictable(enc));
        }
        let _ = at;
        enum K {
            Logic(u32),
            Arith((u32, bool, bool)),
        }
        let k = match op {
            0 => K::Logic(x & y),
            1 => K::Logic(x & !y),
            2 => K::Logic(if rn == 15 { y } else { x | y }),
            3 => K::Logic(if rn == 15 { !y } else { x | !y }),
            4 => K::Logic(x ^ y),
            8 => K::Arith(add_with_carry(x, y, false)),
            10 => K::Arith(add_with_carry(x, y, self.c)),
            11 => K::Arith(add_with_carry(x, !y, self.c)),
            13 => K::Arith(add_with_carry(x, !y, true)),
            14 => K::Arith(add_with_carry(!x, y, true)),
            _ => return Err(Stop::Unsupported(enc)),
        };
        // TST, TEQ, CMN, CMP exist only for AND, EOR, ADD, SUB; r15 as first operand only for MOV/MVN.
        if test && !matches!(op, 0 | 4 | 8 | 13) {
            return Err(Stop::Unpredictable(enc));
        }
        if rn == 15 && !matches!(op, 2 | 3) {
            return Err(Stop::Unpredictable(enc));
        }
        let r = match k {
            K::Logic(r) => {
                if s {
                    self.nz(r);
                    self.c = shc;
                }
                r
            }
            K::Arith((r, c, v)) => {
                if s {
                    self.nz(r);
                    self.c = c;
                    self.v = v;
                }
                r
            }
        };
        if !test {
            self.r[rd as usize] = r;
        }
        Ok(())
    }

    fn exec32(&mut self, bus: &mut dyn Bus, at: u32, hw1: u32, hw2: u32) -> Res {
        let enc = hw1 << 16 | hw2;
        let rn = hw1 & 15;
        let rd = (hw2 >> 8) & 15;
        let rt = (hw2 >> 12) & 15;
        let rm = hw2 & 15;
        let op1 = (hw1 >> 11) & 3;
        let s = hw1 & 0x10 != 0;
        if op1 == 1 {
            if hw1 & 0x600 == 0 {
                if hw1 & 0x40 == 0 {
                    return self.multiple(bus, enc, hw1, hw2);
                }
                return self.dual_table(bus, at, enc, hw1, hw2);
            }
            if hw1 & 0x600 == 0x200 {
                // data processing, shifted register
                if rm == 15 {
                    return Err(Stop::Unpredictable(enc));
                }
                let imm5 = ((hw2 >> 12) & 7) << 2 | ((hw2 >> 6) & 3);
                if hw2 & 0x8000 != 0 {
                    return Err(Stop::Unsupported(enc));
                }
                if (hw1 >> 5) & 15 == 6 && !s && hw2 & 0x10 == 0 {
                    // PKHBT / PKHTB (DSP)
                    if rd == 15 || rn == 15 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let (n, m) = (self.r[rn as usize], self.r[rm as usize]);
                    self.r[rd as usize] = if hw2 & 0x20 == 0 {
                        (m << imm5) & 0xffff_0000 | (n & 0xffff)
                    } else {
                        let sh = if imm5 == 0 { 31 } else { imm5 };
                        (n & 0xffff_0000) | (((m as i32) >> sh) as u32 & 0xffff)
                    };
                    return Ok(());
                }
                let (ty, n) = imm_shift((hw2 >> 4) & 3, imm5);
                let (y, c) = shift_c(self.r[rm as usize], ty, n, self.c);
                return self.dp32(enc, at, (hw1 >> 5) & 15, s, rn, rd, y, c);
            }
            return Err(Stop::Unsupported(enc));
        }
        if op1 == 2 {
            if hw2 & 0x8000 != 0 {
                return self.branch32(at, enc, hw1, hw2);
            }
            let imm12 = ((hw1 >> 10) & 1) << 11 | ((hw2 >> 12) & 7) << 8 | (hw2 & 0xff);
            if hw1 & 0x200 == 0 {
                let (y, c) = expand_imm_c(imm12, self.c);
                return self.dp32(enc, at, (hw1 >> 5) & 15, s, rn, rd, y, c);
            }
            // plain binary immediate
            if rd == 15 {
                return Err(Stop::Unpredictable(enc));
            }
            let lsb = ((hw2 >> 12) & 7) << 2 | ((hw2 >> 6) & 3);
            let low5 = hw2 & 31;
            // Saturation and bit-field instructions: bit 10 of the first halfword and bit 5 of the
            // second are (0), UNPREDICTABLE when set.
            if hw1 & 0x100 != 0 && (hw1 & 0x400 != 0 || hw2 & 0x20 != 0) {
                return Err(Stop::Unpredictable(enc));
            }
            match (hw1 >> 4) & 31 {
                0b00000 | 0b01010 => {
                    let base = if rn == 15 {
                        at.wrapping_add(4) & !3
                    } else {
                        self.r[rn as usize]
                    };
                    self.r[rd as usize] = if (hw1 >> 4) & 31 == 0 {
                        base.wrapping_add(imm12)
                    } else {
                        base.wrapping_sub(imm12)
                    };
                }
                0b00100 => self.r[rd as usize] = rn << 12 | imm12,
                0b01100 => self.r[rd as usize] = (self.r[rd as usize] & 0xffff) | (rn << 12 | imm12) << 16,
                0b10000 | 0b10010 | 0b11000 | 0b11010 => {
                    // SSAT / USAT (the Q flag is not modelled)
                    if rn == 15 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let asr = (hw1 >> 5) & 1 != 0;
                    if asr && lsb == 0 {
                        return Err(Stop::Unsupported(enc)); // SSAT16 / USAT16
                    }
                    let v = self.r[rn as usize];
                    let x = if asr {
                        (v as i32 >> lsb) as i64
                    } else {
                        ((v << lsb) as i32) as i64
                    };
                    let unsigned = (hw1 >> 7) & 1 != 0;
                    let (lo, hi) = if unsigned {
                        (0, (1i64 << low5) - 1)
                    } else {
                        (-(1i64 << low5), (1i64 << low5) - 1)
                    };
                    self.r[rd as usize] = x.clamp(lo, hi) as u32;
                }
                0b10100 | 0b11100 => {
                    if rn == 15 || lsb + low5 > 31 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let width = low5 + 1;
                    let field = (self.r[rn as usize] >> lsb) & (((1u64 << width) - 1) as u32);
                    self.r[rd as usize] = if (hw1 >> 4) & 31 == 0b10100 {
                        sext(field, width)
                    } else {
                        field
                    };
                }
                0b10110 => {
                    if low5 < lsb {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let width = low5 - lsb + 1;
                    let mask = (((1u64 << width) - 1) as u32) << lsb;
                    let src = if rn == 15 { 0 } else { self.r[rn as usize] };
                    self.r[rd as usize] = (self.r[rd as usize] & !mask) | ((src << lsb) & mask);
                }
                _ => return Err(Stop::Unsupported(enc)),
            }
            return Ok(());
        }
        // op1 == 3
        if hw1 & 0x400 != 0 {
            return Err(Stop::Unsupported(enc)); // coprocessor
        }
        let sub = (hw1 >> 4) & 0x7f;
        if sub & 0b1110001 == 0 {
            return self.single(bus, at, enc, hw1, hw2, false);
        }
        if sub & 0b1100001 == 1 && (sub >> 1) & 3 != 3 {
            return self.single(bus, at, enc, hw1, hw2, true);
        }
        if rd == 15 {
            return Err(Stop::Unpredictable(enc));
        }
        if sub >> 4 == 0b010 {
            // data processing (register)
            if hw2 & 0xf000 != 0xf000 {
                return Err(Stop::Unsupported(enc));
            }
            if rm == 15 {
                return Err(Stop::Unpredictable(enc));
            }
            if hw1 & 0x80 == 0 {
                if hw2 & 0xf0 == 0 {
                    if rn == 15 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let (r, c) = shift_c(self.r[rn as usize], (hw1 >> 5) & 3, self.r[rm as usize] & 0xff, self.c);
                    self.r[rd as usize] = r;
                    if s {
                        self.nz(r);
                        self.c = c;
                    }
                    return Ok(());
                }
                if hw2 & 0x80 != 0 && hw2 & 0x40 == 0 {
                    let v = self.r[rm as usize].rotate_right(((hw2 >> 4) & 3) * 8);
                    let e = match (hw1 >> 4) & 7 {
                        0 => sext(v & 0xffff, 16),
                        1 => v & 0xffff,
                        4 => sext(v & 0xff, 8),
                        5 => v & 0xff,
                        op @ (2 | 3) => {
                            // SXTB16 / UXTB16 / SXTAB16 / UXTAB16: two halfwords, added separately
                            let half = |b: u32| if op == 2 { sext(b & 0xff, 8) & 0xffff } else { b & 0xff };
                            let (mut lo, mut hi) = (half(v), half(v >> 16));
                            if rn != 15 {
                                let a = self.r[rn as usize];
                                lo = (lo + (a & 0xffff)) & 0xffff;
                                hi = (hi + (a >> 16)) & 0xffff;
                            }
                            self.r[rd as usize] = hi << 16 | lo;
                            return Ok(());
                        }
                        _ => return Err(Stop::Unsupported(enc)),
                    };
                    self.r[rd as usize] = if rn == 15 {
                        e
                    } else {
                        self.r[rn as usize].wrapping_add(e)
                    };
                    return Ok(());
                }
                return Err(Stop::Unsupported(enc));
            }
            if hw1 & 0xfff0 == 0xfa80 && hw2 & 0xc0 == 0x80 {
                if [rn, rm, rd].iter().any(|&r| r == 13 || r == 15) {
                    return Err(Stop::Unpredictable(enc));
                }
                let x = self.r[rm as usize] as i32;
                let y = self.r[rn as usize] as i32;
                self.r[rd as usize] = match (hw2 >> 4) & 3 {
                    0 => x.saturating_add(y),
                    1 => x.saturating_add(y.saturating_mul(2)),
                    2 => x.saturating_sub(y),
                    _ => x.saturating_sub(y.saturating_mul(2)),
                } as u32;
                return Ok(());
            }
            if hw2 & 0xf0 == 0x80 && (hw1 >> 4) & 7 == 2 {
                // SEL: each byte from Rn where its GE flag is set, else from Rm
                if rn == 15 {
                    return Err(Stop::Unpredictable(enc));
                }
                let (n, m) = (self.r[rn as usize], self.r[rm as usize]);
                let mut r = 0;
                for i in 0..4 {
                    let from = if self.ge >> i & 1 != 0 { n } else { m };
                    r |= from & 0xff << (8 * i);
                }
                self.r[rd as usize] = r;
                return Ok(());
            }
            if hw2 & 0xa0 == 0 {
                // Parallel add/sub: clamp integer lanes for the saturating
                // forms and derive GE from their range for the ordinary forms.
                let saturate = hw2 & 0x10 != 0;
                if rn == 15 || saturate && [rn, rm, rd].contains(&13) {
                    return Err(Stop::Unpredictable(enc));
                }
                let signed = hw2 & 0x40 == 0;
                let (n, m) = (self.r[rn as usize], self.r[rm as usize]);
                let lane = |v: u32, lo: u32, w: u32| -> i64 {
                    let x = (v >> lo) & ((1u32 << w) - 1);
                    if signed { sext(x, w) as i32 as i64 } else { x as i64 }
                };
                // (result, low bit, width, its GE flags set)
                let sum_ge = |s: i64, w: u32| if signed { s >= 0 } else { s >= 1 << w };
                let lanes: Vec<(i64, u32, u32, bool)> = match (hw1 >> 4) & 7 {
                    0b000 => (0..4)
                        .map(|i| {
                            let s = lane(n, 8 * i, 8) + lane(m, 8 * i, 8);
                            (s, 8 * i, 8, sum_ge(s, 8))
                        })
                        .collect(),
                    0b100 => (0..4)
                        .map(|i| {
                            let d = lane(n, 8 * i, 8) - lane(m, 8 * i, 8);
                            (d, 8 * i, 8, d >= 0)
                        })
                        .collect(),
                    0b001 => (0..2)
                        .map(|i| {
                            let s = lane(n, 16 * i, 16) + lane(m, 16 * i, 16);
                            (s, 16 * i, 16, sum_ge(s, 16))
                        })
                        .collect(),
                    0b101 => (0..2)
                        .map(|i| {
                            let d = lane(n, 16 * i, 16) - lane(m, 16 * i, 16);
                            (d, 16 * i, 16, d >= 0)
                        })
                        .collect(),
                    0b010 => {
                        let diff = lane(n, 0, 16) - lane(m, 16, 16);
                        let sum = lane(n, 16, 16) + lane(m, 0, 16);
                        vec![(diff, 0, 16, diff >= 0), (sum, 16, 16, sum_ge(sum, 16))]
                    }
                    0b110 => {
                        let sum = lane(n, 0, 16) + lane(m, 16, 16);
                        let diff = lane(n, 16, 16) - lane(m, 0, 16);
                        vec![(sum, 0, 16, sum_ge(sum, 16)), (diff, 16, 16, diff >= 0)]
                    }
                    _ => return Err(Stop::Unsupported(enc)),
                };
                let (mut r, mut ge) = (0u32, 0u8);
                for (v, lo, w, set) in lanes {
                    let v = match (saturate, signed) {
                        (false, _) => v,
                        (true, false) => v.clamp(0, (1 << w) - 1),
                        (true, true) => v.clamp(-(1 << (w - 1)), (1 << (w - 1)) - 1),
                    };
                    r |= (v as u32 & ((1u32 << w) - 1)) << lo;
                    if set {
                        ge |= (((1u32 << (w / 8)) - 1) << (lo / 8)) as u8;
                    }
                }
                self.r[rd as usize] = r;
                if !saturate {
                    self.ge = ge;
                }
                return Ok(());
            }
            if hw2 & 0xc0 == 0x80 {
                let v = self.r[rm as usize];
                if rn != rm {
                    return Err(Stop::Unpredictable(enc));
                }
                self.r[rd as usize] = match ((hw1 >> 4) & 7, (hw2 >> 4) & 3) {
                    (1, 0) => v.swap_bytes(),
                    (1, 1) => (v >> 8 & 0x00ff_00ff) | (v << 8 & 0xff00_ff00),
                    (1, 2) => v.reverse_bits(),
                    (1, 3) => sext((v & 0xff) << 8 | (v >> 8 & 0xff), 16),
                    (3, 0) => v.leading_zeros(),
                    _ => return Err(Stop::Unsupported(enc)),
                };
                return Ok(());
            }
            return Err(Stop::Unsupported(enc));
        }
        let ra = rt;
        if rn == 15 || rm == 15 {
            return Err(Stop::Unpredictable(enc));
        }
        let (x, y) = (self.r[rn as usize], self.r[rm as usize]);
        if sub >> 3 == 0b0110 {
            let acc = if ra == 15 { 0 } else { self.r[ra as usize] };
            let r = match (sub & 7, (hw2 >> 4) & 15) {
                (0, 0) => acc.wrapping_add(x.wrapping_mul(y)),
                (0, 1) => {
                    if ra == 15 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    acc.wrapping_sub(x.wrapping_mul(y))
                }
                (1, k) if k < 4 => {
                    let a = if k & 2 != 0 { (x as i32) >> 16 } else { x as i16 as i32 };
                    let b = if k & 1 != 0 { (y as i32) >> 16 } else { y as i16 as i32 };
                    acc.wrapping_add(a.wrapping_mul(b) as u32)
                }
                (5, k) if k < 2 => {
                    let p = (acc as i64) << 32;
                    let t = p.wrapping_add((x as i32 as i64) * (y as i32 as i64));
                    ((if k == 1 { t.wrapping_add(0x8000_0000) } else { t }) >> 32) as u32
                }
                // SMMLS(R); with Ra = 15 the encoding is PACG in ARMv8.1-M
                (6, k) if k < 2 && ra != 15 => {
                    let p = (acc as i64) << 32;
                    let t = p.wrapping_sub((x as i32 as i64) * (y as i32 as i64));
                    ((if k == 1 { t.wrapping_add(0x8000_0000) } else { t }) >> 32) as u32
                }
                _ => return Err(Stop::Unsupported(enc)),
            };
            self.r[rd as usize] = r;
            return Ok(());
        }
        if sub >> 3 == 0b0111 {
            let (lo, hi) = (rt as usize, rd as usize);
            match (sub & 7, (hw2 >> 4) & 15) {
                (1, 15) | (3, 15) => {
                    if rt != 15 {
                        return Err(Stop::Unpredictable(enc));
                    }
                    self.r[hi] = if y == 0 {
                        0
                    } else if sub & 7 == 1 {
                        (x as i32).wrapping_div(y as i32) as u32
                    } else {
                        x / y
                    };
                }
                (0, 0) | (2, 0) | (4, 0) | (6, 0) => {
                    if lo == 15 || lo == hi {
                        return Err(Stop::Unpredictable(enc));
                    }
                    let p = if sub & 2 == 0 {
                        ((x as i32 as i64) * (y as i32 as i64)) as u64
                    } else {
                        x as u64 * y as u64
                    };
                    let acc = if sub & 4 != 0 {
                        (self.r[hi] as u64) << 32 | self.r[lo] as u64
                    } else {
                        0
                    };
                    let r = p.wrapping_add(acc);
                    self.r[lo] = r as u32;
                    self.r[hi] = (r >> 32) as u32;
                }
                (6, 6) => {
                    if lo == 15 || lo == hi {
                        return Err(Stop::Unpredictable(enc)); // UMAAL
                    }
                    let r = x as u64 * y as u64 + self.r[hi] as u64 + self.r[lo] as u64;
                    self.r[lo] = r as u32;
                    self.r[hi] = (r >> 32) as u32;
                }
                _ => return Err(Stop::Unsupported(enc)),
            }
            return Ok(());
        }
        Err(Stop::Unsupported(enc))
    }

    fn multiple(&mut self, bus: &mut dyn Bus, enc: u32, hw1: u32, hw2: u32) -> Res {
        let n = (hw1 & 15) as usize;
        let wback = hw1 & 0x20 != 0;
        let load = hw1 & 0x10 != 0;
        let count = hw2.count_ones();
        let mode = (hw1 >> 7) & 3;
        if n == 15 || hw2 & 0x2000 != 0 || (!load && hw2 & 0x8000 != 0) {
            return Err(Stop::Unpredictable(enc));
        }
        if count == 0 || load && hw2 & 0xc000 == 0xc000 {
            return Err(Stop::Unpredictable(enc));
        }
        let base = self.r[n];
        let (start, end) = match mode {
            1 => (base, base.wrapping_add(4 * count)),
            2 => (base.wrapping_sub(4 * count), base.wrapping_sub(4 * count)),
            _ => return Err(Stop::Unsupported(enc)),
        };
        if wback && hw2 >> n & 1 != 0 {
            return Err(Stop::Unpredictable(enc));
        }
        if start & 3 != 0 {
            return Err(Stop::Unaligned(start));
        }
        let mut addr = start;
        let mut target = None;
        if load {
            for i in 0..16 {
                if hw2 >> i & 1 != 0 {
                    let v = bus.read(addr, 4);
                    if i == 15 {
                        target = Some(v);
                    } else {
                        self.r[i] = v;
                    }
                    addr = addr.wrapping_add(4);
                }
            }
        } else {
            for i in 0..15 {
                if hw2 >> i & 1 != 0 {
                    bus.write(addr, 4, self.r[i]);
                    addr = addr.wrapping_add(4);
                }
            }
        }
        if wback {
            self.r[n] = end;
        }
        if let Some(t) = target {
            self.bx(t)?;
        }
        Ok(())
    }

    fn dual_table(&mut self, bus: &mut dyn Bus, at: u32, enc: u32, hw1: u32, hw2: u32) -> Res {
        let n = hw1 & 15;
        let p = hw1 & 0x100 != 0;
        let u = hw1 & 0x80 != 0;
        let w = hw1 & 0x20 != 0;
        let load = hw1 & 0x10 != 0;
        if !p && !w {
            if u && load && hw2 & 0xffe0 == 0xf000 {
                // TBB / TBH
                let m = hw2 & 15;
                if m == 15 || m == 13 || n == 13 {
                    return Err(Stop::Unpredictable(enc));
                }
                let base = self.reg(n, at);
                let idx = self.r[m as usize];
                let half = if hw2 & 0x10 != 0 {
                    bus.read(base.wrapping_add(idx.wrapping_mul(2)), 2)
                } else {
                    bus.read(base.wrapping_add(idx), 1)
                };
                self.pc = at.wrapping_add(4).wrapping_add(2 * half);
                return Ok(());
            }
            // LDREX / STREX (word, offset in words), LDREXB/H / STREXB/H.
            let t = (hw2 >> 12) & 15;
            let (size, imm, d) = if !u {
                (4, (hw2 & 0xff) * 4, (hw2 >> 8) & 15)
            } else {
                let size = match (hw2 >> 4) & 15 {
                    4 => 1,
                    5 => 2,
                    _ => return Err(Stop::Unsupported(enc)),
                };
                if hw2 & 0x0f00 != 0x0f00 {
                    return Err(Stop::Unsupported(enc));
                }
                (size, 0, hw2 & 15)
            };
            if n == 15 || t == 13 || t == 15 {
                return Err(Stop::Unpredictable(enc));
            }
            let addr = self.r[n as usize].wrapping_add(imm);
            if load {
                if d != 15 {
                    return Err(Stop::Unpredictable(enc));
                }
                if addr % size != 0 {
                    return Err(Stop::Unaligned(enc));
                }
                self.r[t as usize] = bus.read(addr, size);
                self.excl = Some((addr, size));
                return Ok(());
            }
            if d == 13 || d == 15 || d == n || d == t {
                return Err(Stop::Unpredictable(enc));
            }
            if addr % size != 0 {
                return Err(Stop::Unaligned(enc));
            }
            let ok = self.excl.take() == Some((addr, size));
            if ok {
                bus.write(addr, size, self.r[t as usize]);
            }
            self.r[d as usize] = u32::from(!ok);
            return Ok(());
        }
        let (t, t2) = ((hw2 >> 12) & 15, (hw2 >> 8) & 15);
        let imm = (hw2 & 0xff) * 4;
        if t == 15 || t2 == 15 {
            return Err(Stop::Unpredictable(enc));
        }
        if load && t == t2 || w && (n == 15 || n == t || n == t2) {
            return Err(Stop::Unpredictable(enc));
        }
        let base = if n == 15 {
            at.wrapping_add(4) & !3
        } else {
            self.r[n as usize]
        };
        let off = if u {
            base.wrapping_add(imm)
        } else {
            base.wrapping_sub(imm)
        };
        let addr = if p { off } else { base };
        if addr & 3 != 0 {
            return Err(Stop::Unaligned(addr));
        }
        if load {
            self.r[t as usize] = bus.read(addr, 4);
            self.r[t2 as usize] = bus.read(addr.wrapping_add(4), 4);
        } else {
            if n == 15 {
                return Err(Stop::Unpredictable(enc));
            }
            bus.write(addr, 4, self.r[t as usize]);
            bus.write(addr.wrapping_add(4), 4, self.r[t2 as usize]);
        }
        if w {
            self.r[n as usize] = off;
        }
        Ok(())
    }

    fn branch32(&mut self, at: u32, enc: u32, hw1: u32, hw2: u32) -> Res {
        let s = (hw1 >> 10) & 1;
        let (j1, j2) = ((hw2 >> 13) & 1, (hw2 >> 11) & 1);
        let imm11 = hw2 & 0x7ff;
        let far = || {
            let (i1, i2) = (!(j1 ^ s) & 1, !(j2 ^ s) & 1);
            sext(s << 24 | i1 << 23 | i2 << 22 | (hw1 & 0x3ff) << 12 | imm11 << 1, 25)
        };
        match (hw2 >> 12) & 5 {
            0 => {
                let c = (hw1 >> 6) & 15;
                if c >= 14 {
                    if hw1 == 0xf3af && hw2 & 0xff00 == 0x8000 {
                        return match hw2 & 0xff {
                            0 => Ok(()), // NOP.W
                            1 => Err(Stop::Event("yield".into())),
                            2 => Err(Stop::Event("wfe".into())),
                            3 => Err(Stop::Event("wfi".into())),
                            4 => Err(Stop::Event("sev".into())),
                            _ => Err(Stop::Unsupported(enc)),
                        };
                    }
                    if hw1 == 0xf3bf && hw2 & 0xff0f == 0x8f0f {
                        // Memory barriers over the full system.
                        return match (hw2 >> 4) & 15 {
                            4 => Err(Stop::Event("dsb".into())),
                            5 => Err(Stop::Event("dmb".into())),
                            6 => Err(Stop::Event("isb".into())),
                            _ => Err(Stop::Unsupported(enc)),
                        };
                    }
                    let special = |sysm: u32| {
                        Some(match sysm {
                            5 => "ipsr",
                            8 => "msp",
                            9 => "psp",
                            16 => "primask",
                            17 => "basepri",
                            18 => "basepri_max",
                            19 => "faultmask",
                            20 => "control",
                            _ => return None,
                        })
                    };
                    if hw1 == 0xf3ef && hw2 & 0xf000 == 0x8000 {
                        // MRS
                        let rd = (hw2 >> 8) & 15;
                        if rd == 13 || rd == 15 {
                            return Err(Stop::Unpredictable(enc));
                        }
                        return match special(hw2 & 0xff) {
                            Some(name) => Err(Stop::Event(format!("mrs {name}"))),
                            None => Err(Stop::Unsupported(enc)),
                        };
                    }
                    if hw1 & 0xfff0 == 0xf380 && hw2 & 0xf300 == 0x8000 {
                        // MSR to a special register other than the APSR (mask field `10`).
                        // Writing a stack pointer or CONTROL changes the stack in use: not
                        // something a function-level model follows.
                        let rn = hw1 & 15;
                        if rn == 13 || rn == 15 {
                            return Err(Stop::Unpredictable(enc));
                        }
                        return match special(hw2 & 0xff) {
                            Some(name) if hw2 & 0x0c00 == 0x0800 && !matches!(hw2 & 0xff, 8 | 9 | 20) => {
                                Err(Stop::Event(format!("msr {name}")))
                            }
                            _ => Err(Stop::Unsupported(enc)),
                        };
                    }
                    if hw1 & 0xfff0 == 0xf7f0 && hw2 & 0xf000 == 0xa000 {
                        return Err(Stop::Udf);
                    }
                    return Err(Stop::Unsupported(enc));
                }
                if self.it & 0xf != 0 {
                    return Err(Stop::Unpredictable(enc));
                }
                if self.cond(c) {
                    let off = sext(s << 20 | j2 << 19 | j1 << 18 | (hw1 & 0x3f) << 12 | imm11 << 1, 21);
                    self.pc = at.wrapping_add(4).wrapping_add(off);
                }
            }
            1 => self.pc = at.wrapping_add(4).wrapping_add(far()),
            5 => {
                self.r[14] = at.wrapping_add(4) | 1;
                self.pc = at.wrapping_add(4).wrapping_add(far());
            }
            _ => return Err(Stop::Unsupported(enc)),
        }
        Ok(())
    }

    /// Single-register loads and stores (byte, halfword, word).
    fn single(&mut self, bus: &mut dyn Bus, at: u32, enc: u32, hw1: u32, hw2: u32, load: bool) -> Res {
        let n = hw1 & 15;
        let t = (hw2 >> 12) & 15;
        let size = 1u32 << ((hw1 >> 5) & 3);
        let signed = hw1 & 0x100 != 0;
        if size > 4 || (!load && (signed || n == 15)) || (signed && size == 4) {
            return Err(Stop::Unsupported(enc));
        }
        let mut wback = None;
        let addr;
        if n == 15 {
            let base = at.wrapping_add(4) & !3;
            let imm = hw2 & 0xfff;
            addr = if hw1 & 0x80 != 0 {
                base.wrapping_add(imm)
            } else {
                base.wrapping_sub(imm)
            };
        } else if hw1 & 0x80 != 0 {
            addr = self.r[n as usize].wrapping_add(hw2 & 0xfff);
        } else if hw2 & 0x800 != 0 {
            let (p, u, w) = (hw2 & 0x400 != 0, hw2 & 0x200 != 0, hw2 & 0x100 != 0);
            if p && u && !w {
                return Err(Stop::Unsupported(enc)); // unprivileged forms
            }
            if !p && !w {
                return Err(Stop::Unsupported(enc));
            }
            let imm = hw2 & 0xff;
            let base = self.r[n as usize];
            let off = if u {
                base.wrapping_add(imm)
            } else {
                base.wrapping_sub(imm)
            };
            addr = if p { off } else { base };
            if w {
                if n == t {
                    return Err(Stop::Unpredictable(enc));
                }
                wback = Some(off);
            }
        } else if hw2 & 0xfc0 == 0 {
            let m = hw2 & 15;
            if m == 15 || m == 13 {
                return Err(Stop::Unpredictable(enc));
            }
            addr = self.r[n as usize].wrapping_add(self.r[m as usize] << ((hw2 >> 4) & 3));
        } else {
            return Err(Stop::Unsupported(enc));
        }
        if load {
            if t == 15 && size != 4 {
                // PLD / PLI and the unallocated hints are NOPs, but the forms with writeback
                // are UNPREDICTABLE (ARMv7-M tables A5-19 and A5-20).
                if wback.is_some() {
                    return Err(Stop::Unpredictable(enc));
                }
                return Ok(()); // PLD / PLI: memory hints
            }
            let raw = bus.read(addr, size);
            let v = if signed { sext(raw, size * 8) } else { raw };
            if let Some(b) = wback {
                self.r[n as usize] = b;
            }
            if t == 15 {
                self.bx(v)?;
            } else {
                self.r[t as usize] = v;
            }
        } else {
            if t == 15 {
                return Err(Stop::Unpredictable(enc));
            }
            bus.write(addr, size, self.r[t as usize]);
            if let Some(b) = wback {
                self.r[n as usize] = b;
            }
        }
        Ok(())
    }
}
