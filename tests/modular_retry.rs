//! Conditional progress of a modular attempt is separate from the result
//! after following the callee (#280).
use cverif::c::parse_text;
use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::{fs, path::Path, process::Command};

const SOURCE: &str = "
unsigned helper(unsigned n) {
    if (n & 1) return 5;
    return 6;
}
unsigned caller(unsigned n, unsigned kind) {
    if (kind) return helper(n);
    return helper(n);
}";
const SYMBOLS: &str = "00001000 T caller\n00001008 T helper\n";
// The binary adds two when kind == 0. This changes the argument seen
// by a modular comparison but preserves the only bit the helper uses.
// cmp r1,#0 ; bne call ; adds r0,#2 ; call: b helper
// helper: lsls r1,r0,#31 ; bmi odd ; movs r0,#6 ; bx lr ; odd: movs r0,#5 ; bx lr
const CODE: &[u8] = &[
    0, 0x29, 0, 0xd1, 2, 0x30, 0xff, 0xe7, 0xc1, 7, 1, 0xd4, 6, 0x20, 0x70, 0x47, 5, 0x20, 0x70, 0x47,
];

fn options() -> Options {
    let mut opts = Options::default();
    opts.only.push("caller".into());
    opts.limits.max_depth = 1;
    opts.merge = false;
    opts.joins = false;
    opts.jobs = 1;
    opts
}

#[test]
fn bounded_retry_keeps_attempts_separate() {
    let prog = parse_text("calls.c", SOURCE, &Default::default()).unwrap();
    let image = Image::from_raw(CODE, 0x1000, SYMBOLS).unwrap();
    let mut short = options();
    short.limits.max_paths = 1;
    let first = verify(&prog, &image, &short);
    let f = &first.funcs[0];
    assert!(matches!(f.status, Status::Bounded(_)), "{f:?}");
    assert_eq!(f.paths, 1);
    assert!(f.modular_attempt.is_none());
    assert_eq!(first.bin.0, 6);
    assert_ne!(first.src.0, 0);

    let mut opts = options();
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("modular-retry-{}", std::process::id()));
    opts.cache = Some(cache.clone());
    let result = verify(&prog, &image, &opts);
    let caller = &result.funcs[0];
    assert!(matches!(caller.status, Status::Bounded(_)), "{caller:?}");
    assert_eq!((caller.paths, caller.undefined_paths), (0, 0));
    assert!(caller.modulo.is_empty() && !caller.unconditional);
    assert_eq!((result.src.0, result.bin.0), (0, 0));
    assert_eq!(result.score(), 0.0);
    assert!(cverif::report::lcov(&result).contains("LH:0"));
    let drcov = cverif::report::drcov(&result, &image, "caller.bin");
    assert!(drcov.ends_with(b"BB Table: 0 bbs\n"));
    let earlier = caller.modular_attempt.as_ref().unwrap();
    assert_eq!(earlier.followed, "helper");
    assert_eq!(earlier.paths, f.paths);
    assert_eq!(earlier.undefined_paths, f.undefined_paths);
    assert_eq!(earlier.source_points, first.src.0);
    assert_eq!(earlier.binary_bytes, first.bin.0);
    assert_eq!(earlier.modulo, [("helper".into(), "NOT VERIFIED".into())]);
    assert_eq!(earlier.assumes, f.assumes);
    assert_eq!(earlier.given, f.given);
    assert!(caller.work > f.work);

    let hit = verify(&prog, &image, &opts);
    assert!(hit.funcs[0].cached);
    assert_eq!(hit.funcs[0].modular_attempt, caller.modular_attempt);
    assert_eq!((hit.src, hit.bin), (result.src, result.bin));
    opts.only.clear();
    let all = verify(&prog, &image, &opts);
    let caller = all.funcs.iter().find(|f| f.name == "caller").unwrap();
    assert_eq!(
        caller.modular_attempt.as_ref().unwrap().modulo,
        [("helper".into(), "PROVED".into())]
    );
    assert!(caller.modulo.is_empty() && !caller.unconditional);
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn completed_retries_and_empty_attempts_have_no_extra_coverage() {
    let prog = parse_text("calls.c", SOURCE, &Default::default()).unwrap();
    for (offset, changed, depth, status) in [
        (4, 2, 2, "PROVED"),
        (4, 1, 2, "MISMATCH"),
        (3, 0xd0, 1, "BOUNDED"), // retry on the first path
    ] {
        let mut code = CODE.to_vec();
        code[offset] = changed;
        let image = Image::from_raw(&code, 0x1000, SYMBOLS).unwrap();
        let mut opts = options();
        opts.limits.max_depth = depth;
        let result = verify(&prog, &image, &opts);
        let f = &result.funcs[0];
        assert_eq!(f.status.label(), status, "{f:?}");
        assert!(f.modular_attempt.is_none(), "{f:?}");
        assert!(!cverif::report::json(&result, &image, "caller.bin").contains("modular_attempt"));
    }
}

#[test]
fn cli_names_the_conditional_coverage_and_dependency() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("modular-cli-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("caller.bin"), CODE).unwrap();
    fs::write(dir.join("caller.sym"), SYMBOLS).unwrap();
    fs::write(dir.join("caller.c"), SOURCE).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .current_dir(&dir)
        .args([
            "--base",
            "1000",
            "--symbols",
            "caller.sym",
            "--only",
            "caller",
            "--max-depth",
            "1",
            "--no-merge",
            "--no-joins",
            "--json",
            "report.json",
            "caller.bin",
            "caller.c",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("Earlier modular attempt before following helper proved 1 path conditionally"),
        "{text}"
    );
    assert!(
        text.contains("verdict:         no difference found (1 function unproved)"),
        "{text}"
    );
    assert!(text.contains("6 binary bytes, excluded from totals") && text.contains("modulo helper: NOT VERIFIED"));
    let json = fs::read_to_string(dir.join("report.json")).unwrap();
    assert!(json.contains(r#""paths":0,"undefined_paths":0"#));
    assert!(json.contains(
        r#""unconditional":false,"modulo":[],"modular_attempt":{"followed":"helper","paths":1,"undefined_paths":0"#
    ));
    assert!(
        json.contains(r#""binary_bytes":6,"modulo":[{"name":"helper","status":"not verified"}],"assumes":[]"#),
        "{json}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rust_assumptions_stay_with_their_own_attempt() {
    let image = Image::from_raw(CODE, 0x1000, SYMBOLS).unwrap();
    // Only the retry follows the native Rust helper. A caller with a
    // C interface needs no Rust argument convention on its own.
    for abi in ["extern \"C\"", ""] {
        let source = format!(
            r#"
            #[unsafe(no_mangle)]
            pub fn helper(n:u32)->u32 {{
                if n & 1 != 0 {{ 5 }} else {{ 6 }}
            }}
            #[unsafe(no_mangle)]
            pub {abi} fn caller(n:u32,kind:u32)->u32 {{
                if kind != 0 {{ return helper(n); }}
                helper(n)
            }}
        "#
        );
        let prog = parse_text("calls.rs", &source, &Default::default()).unwrap();
        let result = verify(&prog, &image, &options());
        let caller = &result.funcs[0];
        let earlier = caller.modular_attempt.as_ref().unwrap();
        let native = |a: &[String]| a.iter().any(|s| s.contains("Rust word arguments"));
        assert!(native(&caller.assumes));
        assert_eq!(native(&earlier.assumes), abi.is_empty());
    }
}
