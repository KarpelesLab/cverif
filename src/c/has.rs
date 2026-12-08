//! What the compiler that built the binary answers to the preprocessor's feature queries:
//! `__has_builtin(x)`, `__has_attribute(x)`, `__has_c_attribute(x)`, `__has_feature(x)`,
//! `__has_extension(x)`, and whether `defined(__has_builtin)` and the like hold.
//!
//! Code chooses between a built-in and a fallback with them (`#if __has_builtin(__builtin_popcount)`
//! ... `#else` a hand-written version `#endif`).  The source must be read as the compiler
//! read it: verifying the binary against the branch the compiler did not take could prove a
//! binary that differs from what was compiled.  So a query is answered only as the compiler
//! named in the image answers it.  Where cverif does not know that answer it is never
//! guessed: either the `#if` that depends on it is refused (the unit is not read: the
//! compiler is not identified, the operand is not a plain name), or, for a name whose answer
//! alone is not known, the unit is read under both answers and a function is proved only if
//! it is proved under both.  The tables only choose the branch of the source that is read:
//! they give no built-in a meaning.
//!
//! The answers come from the tables below.  Each was checked against the compilers
//! themselves (arm-none-eabi GCC 16; clang 18, 19, 20 and 22 for armv6m / armv7m / armv7em /
//! armv8m.main, soft and hard float, with and without `-std=c99`, `-ffreestanding`,
//! `-fno-builtin`, `-mcmse`, `-fsanitize=`), and `tests/has.rs` checks them again against
//! whatever compilers are installed.  For other versions: a built-in or attribute is taken
//! to stay once a compiler has it (from the release that introduced it, or a later one where
//! the first is not certain); that one is absent is claimed only for the releases checked or
//! known.  What depends on the compiler's flags is answered only where the flags are known
//! (GCC's `__builtin_arm_get_fpscr`, which needs a float ABI other than soft; the
//! sanitizers) or not at all (a library function's plain name, `memcpy`, which
//! `-fno-builtin` takes away).
//!
//! A name whose answer is not known (not in the tables, of a release not checked, of flags
//! not recorded) is not guessed: the unit is read under both answers, and a function is
//! proved only where it is proved under both (see `lex::Preprocessor::query_token`).
//!
//! Where the version checked is the compiler's, the value is the compiler's own (GCC 16
//! gives 202311 for a standard attribute); elsewhere a feature that is present is only
//! known to be nonzero ([`Answer::NonZero`]), which decides `#if X`, `!X`, `X && Y` but not
//! `X == 1`.

use super::target::{Compiler, Target};

/// The answer to one query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Value(i64),
    /// Some nonzero value (present, by a version whose exact value is not known).
    NonZero,
    /// cverif does not know what the compiler answers: why.
    Unknown(String),
}

/// What one compiler family says of a name: present from release `from` on (0: never
/// claimed), absent in releases `absent.0..=absent.1` (`(0, 0)`: nowhere claimed).
#[derive(Clone, Copy)]
struct Avail {
    from: u32,
    absent: (u32, u32),
}

const fn from(v: u32) -> Avail {
    Avail {
        from: v,
        absent: (0, 0),
    }
}
const fn absent(lo: u32, hi: u32) -> Avail {
    Avail {
        from: 0,
        absent: (lo, hi),
    }
}
const fn both(v: u32, lo: u32, hi: u32) -> Avail {
    Avail {
        from: v,
        absent: (lo, hi),
    }
}
const UNKNOWN: Avail = Avail {
    from: 0,
    absent: (0, 0),
};

/// The releases whose answers were checked against the compiler: exact values there.
const GCC_CHECKED: (u32, u32) = (16, 16);
const CLANG_CHECKED: (u32, u32) = (18, 22);

/// Which query a table row answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Builtin,
    Attribute,
    CAttribute,
    /// Both `__has_feature` and `__has_extension`.
    Feature,
}

/// (kind, names, GCC, clang).
type Row = (Kind, &'static str, Avail, Avail);

const ROWS: &[Row] = &[
    // Built-ins.  GCC has `__has_builtin` from 10: an older release never answers.
    (
        Kind::Builtin,
        "__builtin_popcount __builtin_popcountl __builtin_popcountll __builtin_clz __builtin_clzl \
         __builtin_clzll __builtin_ctz __builtin_ctzl __builtin_ctzll __builtin_ffs __builtin_ffsl \
         __builtin_ffsll __builtin_parity __builtin_parityl __builtin_parityll __builtin_bswap16 \
         __builtin_bswap32 __builtin_bswap64 __builtin_expect __builtin_unreachable __builtin_trap \
         __builtin_constant_p __builtin_assume_aligned __builtin_add_overflow __builtin_sub_overflow \
         __builtin_mul_overflow __builtin_sadd_overflow __builtin_saddl_overflow \
         __builtin_saddll_overflow __builtin_uadd_overflow __builtin_uaddl_overflow \
         __builtin_uaddll_overflow __builtin_ssub_overflow __builtin_ssubl_overflow \
         __builtin_ssubll_overflow __builtin_usub_overflow __builtin_usubl_overflow \
         __builtin_usubll_overflow __builtin_smul_overflow __builtin_smull_overflow \
         __builtin_smulll_overflow __builtin_umul_overflow __builtin_umull_overflow \
         __builtin_umulll_overflow __builtin_memcpy __builtin_memmove __builtin_memset \
         __builtin_memcmp __builtin_strlen __builtin_strcmp __builtin_strncmp __builtin_strcpy \
         __builtin_strchr __builtin_abs __builtin_labs __builtin_llabs __builtin_fabs \
         __builtin_fabsf __builtin_sqrt __builtin_sqrtf __builtin_copysign __builtin_copysignf \
         __builtin_inf __builtin_inff __builtin_huge_val __builtin_huge_valf __builtin_nan \
         __builtin_nanf __builtin_isnan __builtin_isinf __builtin_isinf_sign __builtin_isfinite \
         __builtin_signbit __builtin_signbitf __builtin_fpclassify __builtin_isnormal \
         __builtin_alloca __builtin_object_size __builtin_return_address __builtin_frame_address \
         __builtin_prefetch __builtin_va_start __builtin_va_end __builtin_va_copy \
         __builtin_isgreater __builtin_isless __builtin_islessgreater __builtin_isunordered \
         __builtin_fmax __builtin_fmin __builtin_fma __builtin_fmaf __builtin___clear_cache \
         __sync_synchronize __sync_fetch_and_add __sync_val_compare_and_swap \
         __sync_bool_compare_and_swap __sync_lock_test_and_set __sync_lock_release \
         __atomic_load_n __atomic_store_n __atomic_exchange_n __atomic_compare_exchange_n \
         __atomic_fetch_add __atomic_add_fetch __atomic_thread_fence __atomic_signal_fence \
         __atomic_test_and_set __atomic_clear __atomic_always_lock_free __atomic_is_lock_free",
        from(10),
        from(10),
    ),
    (
        Kind::Builtin,
        "__builtin_clrsb __builtin_clrsbl __builtin_clrsbll __builtin_expect_with_probability \
         __builtin_classify_type __builtin_sprintf __builtin_FILE __builtin_LINE \
         __builtin_FUNCTION __builtin_setjmp __builtin_longjmp __builtin_extend_pointer \
         __builtin_eh_return __builtin_frob_return_addr __builtin_extract_return_addr",
        from(10),
        from(18),
    ),
    (Kind::Builtin, "__builtin_dynamic_object_size", from(12), from(10)),
    (Kind::Builtin, "__builtin_issignaling", from(13), from(18)),
    // Keywords GCC answers for (from 10, it seems; claimed from the release checked).
    (
        Kind::Builtin,
        "__builtin_va_arg __builtin_offsetof __builtin_types_compatible_p __builtin_choose_expr \
         __builtin_shufflevector __builtin_convertvector",
        from(16),
        from(18),
    ),
    (
        Kind::Builtin,
        "__builtin_add_overflow_p __builtin_sub_overflow_p __builtin_mul_overflow_p \
         __builtin_speculation_safe_value __builtin_toupper __builtin_apply __builtin_saveregs \
         __builtin_next_arg",
        from(10),
        absent(18, 22),
    ),
    (Kind::Builtin, "__builtin_clear_padding", from(11), absent(18, 22)),
    (Kind::Builtin, "__builtin_iseqsig", from(13), absent(18, 22)),
    (
        Kind::Builtin,
        "__builtin_stdc_bit_width __builtin_stdc_count_ones __builtin_stdc_leading_zeros \
         __builtin_stdc_trailing_zeros __builtin_stdc_has_single_bit",
        from(14),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_stack_save __builtin_shuffle __builtin_has_attribute",
        from(16),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_ctzg __builtin_clzg __builtin_popcountg",
        from(14),
        both(19, 18, 18),
    ),
    (Kind::Builtin, "__builtin_counted_by_ref", from(15), both(20, 18, 19)),
    (
        Kind::Builtin,
        "__builtin_bit_cast __builtin_assume __builtin_rotateleft32 __builtin_bitreverse32 \
         __builtin_memcpy_inline __builtin_elementwise_abs __builtin_launder \
         __builtin_nontemporal_load __c11_atomic_load",
        absent(10, 16),
        from(18),
    ),
    (
        Kind::Builtin,
        "__sync_swap __builtin_is_aligned __builtin_align_up __builtin_align_down",
        absent(10, 16),
        from(10),
    ),
    (
        Kind::Builtin,
        "__builtin_is_constant_evaluated",
        absent(10, 16),
        absent(18, 22),
    ),
    // Library functions' built-in forms, the atomic and `__sync` families (GCC 4 at the
    // latest), checked against GCC 16 and clang 18 to 22.
    (
        Kind::Builtin,
        "__atomic_and_fetch __atomic_compare_exchange __atomic_exchange __atomic_fetch_and \
         __atomic_fetch_nand __atomic_fetch_or __atomic_fetch_sub __atomic_fetch_xor __atomic_load \
         __atomic_nand_fetch __atomic_or_fetch __atomic_store __atomic_sub_fetch __atomic_xor_fetch \
         __builtin___memcpy_chk __builtin___memmove_chk __builtin___memset_chk __builtin___snprintf_chk \
         __builtin___sprintf_chk __builtin___strcat_chk __builtin___strcpy_chk __builtin___strncpy_chk \
         __builtin___vsnprintf_chk __builtin_abort __builtin_bcmp __builtin_bzero __builtin_calloc \
         __builtin_ceil __builtin_ceilf __builtin_cos __builtin_dwarf_cfa __builtin_exp __builtin_floor \
         __builtin_floorf __builtin_fmod __builtin_free __builtin_frexp __builtin_isgreaterequal \
         __builtin_islessequal __builtin_ldexp __builtin_log __builtin_lrint __builtin_lround \
         __builtin_malloc __builtin_memchr __builtin_nans __builtin_nansf __builtin_nearbyint \
         __builtin_pow __builtin_printf __builtin_realloc __builtin_rint __builtin_round \
         __builtin_roundf __builtin_scalbn __builtin_signbitl __builtin_sin __builtin_snprintf \
         __builtin_stpcpy __builtin_strcat __builtin_strdup __builtin_strncat __builtin_strncpy \
         __builtin_strndup __builtin_strrchr __builtin_strstr __builtin_trunc __builtin_truncf \
         __builtin_unwind_init __builtin_vsnprintf __sync_add_and_fetch __sync_and_and_fetch \
         __sync_fetch_and_and __sync_fetch_and_nand __sync_fetch_and_or __sync_fetch_and_sub \
         __sync_fetch_and_xor __sync_nand_and_fetch __sync_or_and_fetch __sync_sub_and_fetch \
         __sync_xor_and_fetch",
        from(10),
        from(18),
    ),
    (
        Kind::Builtin,
        "__builtin_addc __builtin_addcl __builtin_subc",
        from(14),
        from(18),
    ),
    (
        Kind::Builtin,
        "__builtin_alloca_with_align __builtin_thread_pointer",
        from(16),
        from(18),
    ),
    (
        Kind::Builtin,
        "__builtin_aggregate_incoming_address __builtin_apply_args __builtin_return __builtin_exit \
         __builtin_putchar __builtin_puts __builtin_strnlen __builtin_va_arg_pack \
         __builtin_va_arg_pack_len",
        from(10),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_clrsbg __builtin_ffsg __builtin_parityg __builtin_stdc_bit_ceil \
         __builtin_stdc_bit_floor __builtin_stdc_count_zeros __builtin_stdc_first_leading_one \
         __builtin_stdc_first_leading_zero __builtin_stdc_first_trailing_one \
         __builtin_stdc_first_trailing_zero __builtin_stdc_leading_ones __builtin_stdc_trailing_ones",
        from(14),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_assoc_barrier __builtin_set_thread_pointer",
        from(16),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_COLUMN __builtin_addcb __builtin_addcs __builtin_addressof \
         __builtin_alloca_uninitialized __builtin_assume_separate_storage __builtin_bitreverse8 \
         __builtin_bitreverse16 __builtin_bitreverse64 __builtin_char_memchr __builtin_clzs \
         __builtin_complex __builtin_ctzs __builtin_debugtrap __builtin_elementwise_max \
         __builtin_function_start __builtin_isfpclass __builtin_memset_inline __builtin_ms_va_start \
         __builtin_nondeterministic_value __builtin_preserve_access_index \
         __builtin_readcyclecounter __builtin_reduce_add __builtin_rotateleft8 __builtin_rotateleft16 \
         __builtin_rotateleft64 __builtin_rotateright8 __builtin_rotateright16 __builtin_rotateright32 \
         __builtin_rotateright64 __builtin_subcb __builtin_unpredictable __builtin_wmemcpy \
         __c11_atomic_compare_exchange_strong __c11_atomic_exchange __c11_atomic_fetch_add \
         __c11_atomic_init __c11_atomic_is_lock_free __c11_atomic_store __c11_atomic_thread_fence",
        absent(16, 16),
        from(18),
    ),
    (
        Kind::Builtin,
        "__builtin_allow_runtime_check",
        absent(16, 16),
        both(19, 18, 18),
    ),
    (
        Kind::Builtin,
        "__builtin_infer_alloc_token",
        absent(16, 16),
        both(22, 18, 20),
    ),
    (
        Kind::Builtin,
        "__builtin_bswap128 __builtin_cpu_init __builtin_inffrac __builtin_tgmath",
        absent(16, 16),
        absent(18, 22),
    ),
    // The ARM built-ins (GCC's arm-builtins / arm_acle_builtins, clang's BuiltinsARM), as
    // GCC 16 and clang 18 to 22 answer them for armv6m, armv7m, armv7em, armv8m.base,
    // armv8m.main and armv8.1m.main, with every float ABI.  GCC's coprocessor intrinsics
    // (GCC 8) and its DSP, SIMD32 and saturation ones (GCC 10) are there from 10, where its
    // `__has_builtin` starts; `__builtin_arm_get_fpscr` and `__builtin_arm_set_fpscr` (GCC 5)
    // likewise, but only where the float ABI is not soft, and
    // `__builtin_arm_cmse_nonsecure_caller` (GCC 7) only with `-mcmse` (see [`GCC_FLOAT`],
    // [`GCC_CMSE`]).  The others are claimed from the release checked.  Of these clang has
    // every one in every release checked, whatever the core and float ABI.
    (
        Kind::Builtin,
        "__builtin_arm_cdp __builtin_arm_cdp2 __builtin_arm_ldc __builtin_arm_ldc2 \
         __builtin_arm_ldc2l __builtin_arm_ldcl __builtin_arm_mcr __builtin_arm_mcr2 \
         __builtin_arm_mcrr __builtin_arm_mcrr2 __builtin_arm_mrc __builtin_arm_mrc2 \
         __builtin_arm_mrrc __builtin_arm_mrrc2 __builtin_arm_stc __builtin_arm_stc2 \
         __builtin_arm_stc2l __builtin_arm_stcl __builtin_arm_qadd __builtin_arm_qadd16 \
         __builtin_arm_qadd8 __builtin_arm_qasx __builtin_arm_qsax __builtin_arm_qsub \
         __builtin_arm_qsub16 __builtin_arm_qsub8 __builtin_arm_sadd16 __builtin_arm_sadd8 \
         __builtin_arm_sasx __builtin_arm_sel __builtin_arm_shadd16 __builtin_arm_shadd8 \
         __builtin_arm_shasx __builtin_arm_shsax __builtin_arm_shsub16 __builtin_arm_shsub8 \
         __builtin_arm_smlabb __builtin_arm_smlad __builtin_arm_smladx __builtin_arm_smlald \
         __builtin_arm_smlaldx __builtin_arm_smlatb __builtin_arm_smlatt __builtin_arm_smlawb \
         __builtin_arm_smlawt __builtin_arm_smlsd __builtin_arm_smlsdx __builtin_arm_smlsld \
         __builtin_arm_smlsldx __builtin_arm_smuad __builtin_arm_smuadx __builtin_arm_smusd \
         __builtin_arm_smusdx __builtin_arm_ssat __builtin_arm_ssat16 __builtin_arm_ssax \
         __builtin_arm_ssub16 __builtin_arm_ssub8 __builtin_arm_sxtab16 __builtin_arm_sxtb16 \
         __builtin_arm_uadd16 __builtin_arm_uadd8 __builtin_arm_uasx __builtin_arm_uhadd16 \
         __builtin_arm_uhadd8 __builtin_arm_uhasx __builtin_arm_uhsax __builtin_arm_uhsub16 \
         __builtin_arm_uhsub8 __builtin_arm_uqadd16 __builtin_arm_uqadd8 __builtin_arm_uqasx \
         __builtin_arm_uqsax __builtin_arm_uqsub16 __builtin_arm_uqsub8 __builtin_arm_usad8 \
         __builtin_arm_usada8 __builtin_arm_usat __builtin_arm_usat16 __builtin_arm_usax \
         __builtin_arm_usub16 __builtin_arm_usub8 __builtin_arm_uxtab16 __builtin_arm_uxtb16 \
         __builtin_arm_get_fpscr __builtin_arm_set_fpscr",
        from(10),
        from(18),
    ),
    (Kind::Builtin, "__builtin_arm_rbit", from(16), from(18)),
    (
        Kind::Builtin,
        "__builtin_arm_saturation_occurred __builtin_arm_set_saturation \
         __builtin_arm_cmse_nonsecure_caller",
        from(10),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_arm_crc32b __builtin_arm_crc32cb __builtin_arm_crc32ch __builtin_arm_crc32cw \
         __builtin_arm_crc32h __builtin_arm_crc32w __builtin_arm_crypto_aesd __builtin_arm_crypto_aese \
         __builtin_arm_crypto_aesimc __builtin_arm_crypto_aesmc __builtin_arm_crypto_sha1c \
         __builtin_arm_crypto_sha1h __builtin_arm_crypto_sha1m __builtin_arm_crypto_sha1p \
         __builtin_arm_crypto_sha1su0 __builtin_arm_crypto_sha1su1 __builtin_arm_crypto_sha256h \
         __builtin_arm_crypto_sha256h2 __builtin_arm_crypto_sha256su0 __builtin_arm_crypto_sha256su1 \
         __builtin_arm_crypto_vmullp64 __builtin_arm_get_fpscr_nzcvqc __builtin_arm_set_fpscr_nzcvqc \
         __builtin_arm_lane_check",
        from(16),
        absent(18, 22),
    ),
    (
        Kind::Builtin,
        "__builtin_arm_clrex __builtin_arm_ldrex __builtin_arm_strex __builtin_arm_ldrexd \
         __builtin_arm_strexd __builtin_arm_ldaex __builtin_arm_stlex __builtin_arm_cls \
         __builtin_arm_cls64 __builtin_arm_clz __builtin_arm_clz64 __builtin_arm_cmse_TT \
         __builtin_arm_cmse_TTA __builtin_arm_cmse_TTAT __builtin_arm_cmse_TTT __builtin_arm_dbg \
         __builtin_arm_dmb __builtin_arm_dsb __builtin_arm_isb __builtin_arm_nop \
         __builtin_arm_prefetch __builtin_arm_qdbl __builtin_arm_rsr __builtin_arm_rsr64 \
         __builtin_arm_rsrp __builtin_arm_wsr __builtin_arm_wsr64 __builtin_arm_wsrp \
         __builtin_arm_sev __builtin_arm_sevl __builtin_arm_wfe __builtin_arm_wfi __builtin_arm_yield \
         __builtin_arm_smlabt __builtin_arm_smulbb __builtin_arm_smulbt __builtin_arm_smultb \
         __builtin_arm_smultt __builtin_arm_smulwb __builtin_arm_smulwt __builtin_arm_vcvtr_d \
         __builtin_arm_vcvtr_f",
        absent(10, 16),
        from(18),
    ),
    // Attributes (`__has_attribute`: GCC from 5).
    (
        Kind::Attribute,
        "packed aligned unused used noreturn always_inline noinline weak weakref section const \
         pure format format_arg nonnull warn_unused_result deprecated visibility alias cold hot \
         naked interrupt pcs target returns_nonnull malloc constructor destructor cleanup mode \
         may_alias transparent_union alloc_size alloc_align assume_aligned returns_twice flatten \
         no_instrument_function nothrow sentinel vector_size tls_model gnu_inline \
         no_sanitize_address",
        from(5),
        from(10),
    ),
    (
        Kind::Attribute,
        "error warning leaf artificial common nocommon no_split_stack",
        from(5),
        from(18),
    ),
    (
        Kind::Attribute,
        "fallthrough no_profile_instrument_function",
        from(7),
        from(18),
    ),
    (
        Kind::Attribute,
        "cmse_nonsecure_entry cmse_nonsecure_call",
        from(8),
        from(18),
    ),
    (Kind::Attribute, "no_sanitize", from(8), from(10)),
    (
        Kind::Attribute,
        "retain no_stack_protector zero_call_used_regs",
        from(11),
        from(18),
    ),
    (Kind::Attribute, "unavailable", from(12), from(18)),
    (Kind::Attribute, "assume", from(13), from(18)),
    (Kind::Attribute, "counted_by musttail", from(15), from(18)),
    (Kind::Attribute, "flag_enum", from(16), from(18)),
    (Kind::Attribute, "nonstring", from(8), both(22, 18, 20)),
    (Kind::Attribute, "ifunc", from(5), UNKNOWN),
    (
        Kind::Attribute,
        "isr long_call short_call noclone optimize externally_visible designated_init no_reorder \
         no_sanitize_undefined",
        from(5),
        absent(18, 22),
    ),
    (Kind::Attribute, "scalar_storage_order", from(6), absent(18, 22)),
    (Kind::Attribute, "noplt", from(7), absent(18, 22)),
    (
        Kind::Attribute,
        "noipa warn_if_not_aligned patchable_function_entry",
        from(8),
        absent(18, 22),
    ),
    (Kind::Attribute, "copy", from(9), absent(18, 22)),
    (Kind::Attribute, "access noinit symver", from(10), absent(18, 22)),
    (Kind::Attribute, "persistent stack_protect", from(11), absent(18, 22)),
    (Kind::Attribute, "tainted_args", from(12), absent(18, 22)),
    (Kind::Attribute, "strict_flex_array fd_arg", from(13), absent(18, 22)),
    (
        Kind::Attribute,
        "null_terminated_string_arg hardbool",
        from(14),
        absent(18, 22),
    ),
    (
        Kind::Attribute,
        "nodiscard maybe_unused unsequenced reproducible no_icf",
        from(16),
        absent(18, 22),
    ),
    (
        Kind::Attribute,
        "argument_with_type_tag type_tag_for_datatype pointer_with_type_tag",
        absent(5, 16),
        from(10),
    ),
    // Standard attributes (`__has_c_attribute`: GCC from 11).
    (
        Kind::CAttribute,
        "deprecated fallthrough maybe_unused nodiscard",
        from(11),
        from(18),
    ),
    (Kind::CAttribute, "noreturn _Noreturn", from(16), from(18)),
    (Kind::CAttribute, "unsequenced reproducible", from(16), absent(18, 22)),
    // Features (`__has_feature`, `__has_extension`: GCC from 14).  The C11 ones are
    // features in C11 and later, extensions in every mode (see `query`).
    (
        Kind::Feature,
        "c_alignas c_alignof c_atomic c_generic_selections c_static_assert c_thread_local",
        from(14),
        from(10),
    ),
    (
        Kind::Feature,
        "cxx_atomic cxx_alignas cxx_static_assert cxx_thread_local cxx_exceptions cxx_rtti",
        absent(14, 16),
        absent(18, 22),
    ),
    (
        Kind::Feature,
        "nullability c_thread_safety_attributes",
        absent(14, 16),
        from(10),
    ),
    (
        Kind::Feature,
        "attribute_deprecated_with_message attribute_unavailable_with_message \
         enumerator_attributes tls",
        from(16),
        from(18),
    ),
];

/// GCC's built-ins it has only where the float ABI is not soft (`-mfloat-abi=softfp` or
/// `hard`, whatever the core: GCC registers them under `TARGET_MAYBE_HARD_FLOAT`).
const GCC_FLOAT: &str = "__builtin_arm_get_fpscr __builtin_arm_set_fpscr __builtin_arm_get_fpscr_nzcvqc \
     __builtin_arm_set_fpscr_nzcvqc __builtin_arm_lane_check __builtin_arm_crypto_aesd __builtin_arm_crypto_aese \
     __builtin_arm_crypto_aesimc __builtin_arm_crypto_aesmc __builtin_arm_crypto_sha1c __builtin_arm_crypto_sha1h \
     __builtin_arm_crypto_sha1m __builtin_arm_crypto_sha1p __builtin_arm_crypto_sha1su0 __builtin_arm_crypto_sha1su1 \
     __builtin_arm_crypto_sha256h __builtin_arm_crypto_sha256h2 __builtin_arm_crypto_sha256su0 \
     __builtin_arm_crypto_sha256su1 __builtin_arm_crypto_vmullp64";

/// GCC's built-ins it has only with `-mcmse`.
const GCC_CMSE: &str = "__builtin_arm_cmse_nonsecure_caller";

/// Feature names whose answer is whether the unit was built with a sanitizer
/// (`-fsanitize=`): known to be 0 only where its recorded flags have none.
const SANITIZERS: &str = "address_sanitizer thread_sanitizer hwaddress_sanitizer undefined_behavior_sanitizer \
     memory_sanitizer leak_sanitizer safe_stack dataflow_sanitizer coverage_sanitizer";

/// The standard attributes, for which GCC 16's `__has_attribute` gives 202311.
const STANDARD: &str = "deprecated fallthrough maybe_unused nodiscard noreturn _Noreturn unsequenced reproducible";

/// Every query the tables answer, as (operator, operand): for tests that ask the compilers.
#[doc(hidden)]
pub fn table() -> Vec<(&'static str, &'static str)> {
    let mut v = Vec::new();
    for row in ROWS {
        let ops: &[&str] = match row.0 {
            Kind::Builtin => &["__has_builtin"],
            Kind::Attribute => &["__has_attribute"],
            Kind::CAttribute => &["__has_c_attribute"],
            Kind::Feature => &["__has_feature", "__has_extension"],
        };
        for op in ops {
            v.extend(row.1.split_whitespace().map(|n| (*op, n)));
        }
    }
    for op in ["__has_feature", "__has_extension"] {
        v.extend(SANITIZERS.split_whitespace().map(|n| (op, n)));
    }
    v
}

/// The query operators the preprocessor knows of.
pub fn is_query(name: &str) -> bool {
    matches!(
        name,
        "__has_builtin"
            | "__has_attribute"
            | "__has_c_attribute"
            | "__has_cpp_attribute"
            | "__has_feature"
            | "__has_extension"
            | "__has_include"
            | "__has_include_next"
            | "__has_embed"
    )
}

impl Target {
    /// Whether the compiler defines the query operator `op` (`#ifdef __has_builtin`): None
    /// when cverif does not know.  Of an unidentified compiler nothing is known (GCC before
    /// 10 has no `__has_builtin`, clang has had it for long): code that tests for one is
    /// refused, as code that tests `__GNUC__` is (see `lex::COMPILER_MACROS`), unless
    /// `--compiler` names the compiler.
    pub fn has_defined(&self, op: &str) -> Option<bool> {
        if self.compiler == Compiler::Unknown {
            return None;
        }
        if matches!(op, "__has_include" | "__has_include_next") {
            // (GCC from 5; clang has always had them.)
            return Some(!matches!(self.compiler, Compiler::Gcc(a, ..) if a < 5));
        }
        let (gcc_from, clang) = match op {
            "__has_attribute" | "__has_cpp_attribute" => (5, Some(true)),
            "__has_builtin" => (10, Some(true)),
            "__has_c_attribute" => (11, None),
            "__has_feature" | "__has_extension" => (14, Some(true)),
            "__has_embed" => (15, None),
            _ => return Some(false),
        };
        match self.compiler {
            Compiler::Unknown => Some(false),
            // (In C mode from GCC 16 at least; not known of 5 to 15.)
            Compiler::Gcc(a, ..) if op == "__has_cpp_attribute" && (gcc_from..GCC_CHECKED.0).contains(&a) => None,
            Compiler::Gcc(a, ..) => Some(a >= gcc_from),
            Compiler::Clang(a, ..) => match op {
                // (Not in C mode, in the releases checked.)
                "__has_cpp_attribute" => (CLANG_CHECKED.0..=CLANG_CHECKED.1).contains(&a).then_some(false),
                "__has_c_attribute" => (a >= 11).then_some(true),
                "__has_embed" => match a {
                    19.. => Some(true),
                    18 => Some(false),
                    _ => None,
                },
                _ => clang,
            },
        }
    }

    /// What `op(arg)` gives in an `#if` of a unit this compiler built, `arg` being the
    /// single identifier between the parentheses (None: anything else).
    pub fn has_query(&self, op: &str, arg: Option<&str>) -> Answer {
        self.has_query_or_split(op, arg).0
    }

    /// [`has_query`](Self::has_query), and whether an unknown answer is one the unit may be
    /// read under both answers for (see `lex::Preprocessor::query_token`): the compiler is
    /// identified and has the operator, the operand is a name, and only what the compiler
    /// says of that name is not known (not in the tables, a release not checked, an option
    /// not recorded).
    pub(crate) fn has_query_or_split(&self, op: &str, arg: Option<&str>) -> (Answer, bool) {
        let unknown = |why: &str| Answer::Unknown(format!("{op}({}): {why}", arg.unwrap_or("...")));
        if self.compiler == Compiler::Unknown {
            return (
                unknown("the image does not identify the compiler (name it with --compiler)"),
                false,
            );
        }
        if self.has_defined(op) != Some(true) {
            return (
                unknown(&format!(
                    "{} does not define {op}, or cverif does not know whether it does",
                    self.compiler_name()
                )),
                false,
            );
        }
        let answer = self.answer(op, arg);
        let assumable = matches!(answer, Answer::Unknown(_)) && arg.is_some() && op != "__has_cpp_attribute";
        (answer, assumable)
    }

    /// The answer of an identified compiler that has the operator `op`.
    fn answer(&self, op: &str, arg: Option<&str>) -> Answer {
        let unknown = |why: &str| Answer::Unknown(format!("{op}({}): {why}", arg.unwrap_or("...")));
        let kind = match op {
            "__has_builtin" => Kind::Builtin,
            "__has_attribute" => Kind::Attribute,
            "__has_c_attribute" => Kind::CAttribute,
            "__has_feature" | "__has_extension" => Kind::Feature,
            _ => return unknown("cverif does not answer this query"),
        };
        let Some(arg) = arg else {
            return unknown("the operand is not a single identifier");
        };
        // `__packed__` is `packed` (a standard attribute has no such spelling in `[[ ]]`).
        let name = match kind {
            Kind::Attribute => arg
                .strip_prefix("__")
                .and_then(|a| a.strip_suffix("__"))
                .filter(|a| !a.is_empty())
                .unwrap_or(arg),
            _ => arg,
        };
        let (major, checked) = match self.compiler {
            Compiler::Gcc(a, ..) => (a, (GCC_CHECKED.0..=GCC_CHECKED.1).contains(&a)),
            Compiler::Clang(a, ..) => (a, (CLANG_CHECKED.0..=CLANG_CHECKED.1).contains(&a)),
            Compiler::Unknown => return unknown("the compiler is not identified"),
        };
        let gcc = matches!(self.compiler, Compiler::Gcc(..));
        if kind == Kind::Feature && SANITIZERS.split_whitespace().any(|s| s == name) {
            let range = if gcc { (14, GCC_CHECKED.1) } else { CLANG_CHECKED };
            return match self.sanitize {
                Some(false) if (range.0..=range.1).contains(&major) => Answer::Value(0),
                _ => unknown("whether the unit was built with -fsanitize= is not recorded"),
            };
        }
        let Some(row) = ROWS
            .iter()
            .find(|r| r.0 == kind && r.1.split_whitespace().any(|n| n == name))
        else {
            return unknown("not in cverif's tables");
        };
        let avail = if gcc { row.2 } else { row.3 };
        let present = if avail.from != 0 && major >= avail.from {
            true
        } else if avail.absent != (0, 0) && (avail.absent.0..=avail.absent.1).contains(&major) {
            false
        } else {
            return unknown(&format!("cverif does not know the answer of {}", self.compiler_name()));
        };
        // GCC's built-ins of the floating-point unit and of the security extension: as the
        // unit's float ABI (which `-mfloat-abi=hard` records in the image as a whole) and
        // `-mcmse` say.
        let present = present && {
            let float = gcc && kind == Kind::Builtin && GCC_FLOAT.split_whitespace().any(|n| n == name);
            let cmse = gcc && kind == Kind::Builtin && GCC_CMSE.split_whitespace().any(|n| n == name);
            if float {
                match (self.hard_float, self.flags.as_ref().map(|f| f.float_abi.as_deref())) {
                    (true, _) | (_, Some(Some("softfp" | "hard"))) => true,
                    (_, Some(Some("soft"))) => false,
                    _ => return unknown("the unit's float ABI (-mfloat-abi=) is not recorded"),
                }
            } else if cmse {
                match self.cmse {
                    Some(c) => c,
                    None => return unknown("whether the unit was built with -mcmse is not recorded"),
                }
            } else {
                true
            }
        };
        // The C11 features are features in C11 and later only (extensions in every mode).
        let c11 = matches!(
            name,
            "c_alignas" | "c_alignof" | "c_atomic" | "c_generic_selections" | "c_static_assert" | "c_thread_local"
        );
        if present && kind == Kind::Feature && c11 && op == "__has_feature" {
            return match self.stdc_version {
                Some(v) => Answer::Value((v >= 201112) as i64),
                None => unknown("the language standard of the unit is not recorded"),
            };
        }
        if !present {
            return Answer::Value(0);
        }
        if !checked {
            return Answer::NonZero;
        }
        let standard = STANDARD.split_whitespace().any(|s| s == name);
        Answer::Value(match kind {
            Kind::Attribute | Kind::CAttribute if gcc && standard => 202311,
            Kind::CAttribute => match name {
                "fallthrough" => 201910,
                "nodiscard" => 202003,
                "deprecated" => 201904,
                "maybe_unused" => 202106,
                _ => 202202,
            },
            _ => 1,
        })
    }

    fn compiler_name(&self) -> String {
        match self.compiler {
            Compiler::Unknown => "the compiler (not identified)".to_string(),
            Compiler::Gcc(a, b, c) => format!("GCC {a}.{b}.{c}"),
            Compiler::Clang(a, b, c) => format!("clang {a}.{b}.{c}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gcc(v: u32) -> Target {
        Target {
            compiler: Compiler::Gcc(v, 1, 0),
            ..Default::default()
        }
    }

    #[test]
    fn answers() {
        let g16 = gcc(16);
        assert_eq!(
            g16.has_query("__has_builtin", Some("__builtin_popcount")),
            Answer::Value(1)
        );
        assert_eq!(
            gcc(13).has_query("__has_builtin", Some("__builtin_popcount")),
            Answer::NonZero
        );
        assert!(matches!(
            gcc(9).has_query("__has_builtin", Some("__builtin_popcount")),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            g16.has_query("__has_builtin", Some("memcpy")),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            g16.has_query("__has_builtin", Some("__builtin_foo")),
            Answer::Unknown(_)
        ));
        assert_eq!(
            g16.has_query("__has_builtin", Some("__builtin_assume")),
            Answer::Value(0)
        );
        assert_eq!(g16.has_query("__has_attribute", Some("__packed__")), Answer::Value(1));
        assert_eq!(
            g16.has_query("__has_attribute", Some("__fallthrough__")),
            Answer::Value(202311)
        );
        assert_eq!(g16.has_query("__has_extension", Some("c_atomic")), Answer::Value(1));
        assert_eq!(g16.has_query("__has_extension", Some("cxx_atomic")), Answer::Value(0));
        assert!(matches!(
            g16.has_query("__has_feature", Some("c_atomic")),
            Answer::Unknown(_)
        ));
        let mut c99 = gcc(16);
        c99.stdc_version = Some(199901);
        assert_eq!(c99.has_query("__has_feature", Some("c_atomic")), Answer::Value(0));
        assert!(matches!(
            g16.has_query("__has_feature", Some("address_sanitizer")),
            Answer::Unknown(_)
        ));
        c99.sanitize = Some(false);
        assert_eq!(
            c99.has_query("__has_feature", Some("address_sanitizer")),
            Answer::Value(0)
        );
        assert!(matches!(
            gcc(13).has_query("__has_feature", Some("c_atomic")),
            Answer::Unknown(_)
        ));
        assert_eq!(gcc(13).has_defined("__has_feature"), Some(false));
        assert_eq!(Target::default().has_defined("__has_builtin"), None);
        assert_eq!(Target::default().has_defined("__has_include"), None);
        assert_eq!(gcc(4).has_defined("__has_include"), Some(false));
        assert_eq!(gcc(5).has_defined("__has_include"), Some(true));
        assert!(matches!(
            Target::default().has_query("__has_builtin", Some("__builtin_popcount")),
            Answer::Unknown(_)
        ));
    }
}
