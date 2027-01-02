//! Machine-readable coverage output: LCOV for the source side, drcov for the binary side,
//! and a JSON document with everything the verifier established.

use crate::image::{Image, SymKind};
use crate::verify::{BinRange, ByteState, Report, Status};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Per file: line -> (proved points, total points).
fn lines_by_file(r: &Report) -> BTreeMap<&str, BTreeMap<u32, (u32, u32)>> {
    let mut files: BTreeMap<&str, BTreeMap<u32, (u32, u32)>> = BTreeMap::new();
    for p in &r.src_points {
        let e = files.entry(&p.file).or_default().entry(p.line).or_default();
        e.0 += p.proved as u32;
        e.1 += 1;
    }
    files
}

/// Source coverage as an LCOV tracefile.
///
/// A line counts as hit only when every coverage point on it lies on a proved path; lines
/// with several points also get one branch record per point, so partly proved lines show up
/// as partial branch coverage.  A function counts as hit when it was proved (possibly only
/// up to the exploration bound).
pub fn lcov(r: &Report) -> String {
    let mut out = String::new();
    for (file, lines) in lines_by_file(r) {
        let _ = writeln!(out, "TN:cverif");
        let _ = writeln!(out, "SF:{file}");
        // Functions, in order of their first coverage point.
        let mut funcs: Vec<(&str, u32)> = Vec::new();
        for p in r.src_points.iter().filter(|p| p.file == file) {
            match funcs.iter_mut().find(|f| f.0 == p.func) {
                Some(f) => f.1 = f.1.min(p.line),
                None => funcs.push((&p.func, p.line)),
            }
        }
        for (name, line) in &funcs {
            let _ = writeln!(out, "FN:{line},{name}");
        }
        let mut fnh = 0;
        for (name, _) in &funcs {
            let hit = r
                .funcs
                .iter()
                .any(|f| f.name == *name && f.paths > 0 && matches!(f.status, Status::Proved | Status::Bounded(_)))
                || r.src_points
                    .iter()
                    .any(|p| p.file == file && p.func == *name && p.proved);
            fnh += hit as u32;
            let _ = writeln!(out, "FNDA:{},{name}", hit as u32);
        }
        let _ = writeln!(out, "FNF:{}", funcs.len());
        let _ = writeln!(out, "FNH:{fnh}");
        let (mut brf, mut brh) = (0, 0);
        for (&line, &(_, total)) in &lines {
            if total < 2 {
                continue;
            }
            for (i, p) in r
                .src_points
                .iter()
                .filter(|p| p.file == file && p.line == line)
                .enumerate()
            {
                let _ = writeln!(out, "BRDA:{line},0,{i},{}", if p.proved { "1" } else { "0" });
                brf += 1;
                brh += p.proved as u32;
            }
        }
        let _ = writeln!(out, "BRF:{brf}");
        let _ = writeln!(out, "BRH:{brh}");
        let mut lh = 0;
        for (&line, &(proved, total)) in &lines {
            let hit = proved == total;
            lh += hit as u32;
            let _ = writeln!(out, "DA:{line},{}", hit as u32);
        }
        let _ = writeln!(out, "LF:{}", lines.len());
        let _ = writeln!(out, "LH:{lh}");
        let _ = writeln!(out, "end_of_record");
    }
    out
}

/// Binary coverage in DynamoRIO's drcov format (version 2), as read by disassembler
/// coverage plugins: one module (the binary) and one block per proved address range.
pub fn drcov(r: &Report, image: &Image, path: &str) -> Vec<u8> {
    // Coverage of raw images can also include data outside executable segments.
    let (base, end) = image
        .segments
        .iter()
        .filter(|s| s.exec)
        .map(|s| (s.addr, s.addr + s.data.len() as u32))
        .chain(r.bin_ranges.iter().map(|b| (b.start, b.end)))
        .reduce(|(lo, hi), (start, end)| (lo.min(start), hi.max(end)))
        .unwrap_or_default();
    let mut blocks: Vec<(u32, u16)> = Vec::new();
    for b in r.bin_ranges.iter().filter(|b| b.state == ByteState::Proved) {
        let mut a = b.start;
        while a < b.end {
            let n = (b.end - a).min(0xfffe);
            blocks.push((a - base, n as u16));
            a += n;
        }
    }
    let mut out = String::new();
    let _ = writeln!(out, "DRCOV VERSION: 2");
    let _ = writeln!(out, "DRCOV FLAVOR: cverif");
    let _ = writeln!(out, "Module Table: version 2, count 1");
    let _ = writeln!(out, "Columns: id, base, end, entry, checksum, timestamp, path");
    let _ = writeln!(out, " 0, {base:#x}, {end:#x}, 0x0, 0x0, 0x0, {path}");
    let _ = writeln!(out, "BB Table: {} bbs", blocks.len());
    let mut out = out.into_bytes();
    for (off, size) in blocks {
        out.extend_from_slice(&off.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

#[cfg(test)]
#[test]
fn drcov_includes_proved_data_before_the_code() {
    use crate::verify::BinRange;

    let image = Image::from_raw(&[7, 0, 0x70, 0x47], 0x1000, "00001000 2 R k\n00001002 2 T f\n").unwrap();
    let report = Report {
        bin_ranges: vec![BinRange {
            start: 0x1000,
            end: 0x1004,
            state: ByteState::Proved,
        }],
        ..Report::default()
    };
    let out = drcov(&report, &image, "test.bin");
    let (header, block) = out.split_at(out.len() - 8);
    assert!(String::from_utf8_lossy(header).contains("0, 0x1000, 0x1004"));
    assert_eq!(block, [0, 0, 0, 0, 4, 0, 0, 0]);
}

/// Binary coverage per object file, where the image records which file each byte comes
/// from: (object, proved bytes, counted bytes), in address order of first appearance.
/// Bytes of unknown origin are gathered under an empty name.
pub fn object_coverage(r: &Report, image: &Image) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    if image.owners.is_empty() {
        return out;
    }
    for b in r
        .bin_ranges
        .iter()
        .filter(|b| !matches!(b.state, ByteState::Padding | ByteState::SetAside))
    {
        let mut a = b.start;
        while a < b.end {
            let owner = image.owner(a).unwrap_or("");
            // The run of bytes up to the next change of owner.
            let i = image.owners.partition_point(|o| o.0 <= a);
            let end = image.owners.get(i).map_or(b.end, |o| o.0.min(b.end)).max(a + 1);
            let n = (end - a) as usize;
            let slot = match out.iter().position(|o| o.0 == owner) {
                Some(i) => i,
                None => {
                    out.push((owner.to_string(), 0, 0));
                    out.len() - 1
                }
            };
            out[slot].2 += n;
            if b.state == ByteState::Proved {
                out[slot].1 += n;
            }
            a = end;
        }
    }
    out
}

// Preserve integral CLI values even above 2^53 seconds, and any
// fractional part supplied through the library API.
fn json_seconds(time: std::time::Duration) -> String {
    let mut seconds = time.as_secs().to_string();
    if time.subsec_nanos() != 0 {
        let _ = write!(seconds, ".{:09}", time.subsec_nanos());
    }
    seconds
}

#[test]
fn time_limits_keep_their_precision() {
    use std::time::Duration;
    assert_eq!(json_seconds(Duration::from_secs((1 << 53) + 1)), "9007199254740993");
    assert_eq!(json_seconds(Duration::new(7, 3)), "7.000000003");
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The function symbol containing `addr`, with the offset into it.
/// Code coverage of one object file of the image.
#[non_exhaustive]
pub struct ObjectCoverage {
    pub name: String,
    /// The directory of its source file, as the sources were given; empty without source.
    pub dir: String,
    /// Some source file given to the tool has this object's name.
    pub has_source: bool,
    pub proved: usize,
    pub total: usize,
}

/// [`object_coverage`] with each object's source directory, and the totals by directory
/// (objects none of whose functions has source under `(no source function)`), largest first.
#[allow(clippy::type_complexity)]
pub fn coverage_tables(r: &Report, image: &Image) -> (Vec<ObjectCoverage>, Vec<(String, usize, usize, usize)>) {
    let stem = |n: &str| {
        let base = n.rsplit(['/', '\\', '(']).next().unwrap_or(n).trim_end_matches(')');
        base.rsplit_once('.').map_or(base, |x| x.0).to_string()
    };
    let mut dirs: BTreeMap<String, String> = BTreeMap::new();
    for p in &r.src_points {
        let dir = p.file.rsplit_once('/').map_or("", |x| x.0);
        dirs.entry(stem(&p.file)).or_insert_with(|| dir.to_string());
    }
    for (file, _) in &r.skipped_sources {
        dirs.entry(stem(file)).or_default();
    }
    let objects: Vec<ObjectCoverage> = object_coverage(r, image)
        .into_iter()
        .map(|(name, proved, total)| {
            let dir = dirs.get(&stem(&name));
            ObjectCoverage {
                has_source: dir.is_some(),
                dir: dir.cloned().unwrap_or_default(),
                name,
                proved,
                total,
            }
        })
        .collect();
    let mut by_dir: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for o in &objects {
        let key = if o.has_source {
            o.dir.clone()
        } else {
            "(no source function)".to_string()
        };
        let e = by_dir.entry(key).or_default();
        e.0 += o.proved;
        e.1 += o.total;
        e.2 += 1;
    }
    let mut totals: Vec<(String, usize, usize, usize)> = by_dir.into_iter().map(|(d, v)| (d, v.0, v.1, v.2)).collect();
    totals.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    (objects, totals)
}

fn assumes_json(o: &mut String, assumes: &[String]) {
    let _ = write!(o, ",\"assumes\":[");
    for (j, a) in assumes.iter().enumerate() {
        let _ = write!(o, "{}{}", if j > 0 { "," } else { "" }, json_str(a));
    }
    let _ = write!(o, "]");
}

fn modulo_json(o: &mut String, modulo: &[(String, String)]) {
    let _ = write!(o, ",\"modulo\":[");
    for (j, m) in modulo.iter().enumerate() {
        let _ = write!(
            o,
            "{}{{\"name\":{},\"status\":{}}}",
            if j > 0 { "," } else { "" },
            json_str(&m.0),
            json_str(&m.1.to_lowercase())
        );
    }
    o.push(']');
}

fn locate(image: &Image, addr: u32) -> Option<(&str, u32)> {
    image
        .symbols
        .iter()
        .filter(|s| s.kind == SymKind::Func && addr >= s.addr && addr - s.addr < s.size.max(1))
        .map(|s| (s.name.as_str(), addr - s.addr))
        .next()
}

fn range_json(image: &Image, b: &BinRange) -> String {
    let mut o = format!(
        "{{\"start\":{},\"end\":{},\"size\":{},\"state\":\"{}\"",
        b.start,
        b.end,
        b.end - b.start,
        b.state.label()
    );
    if let Some(seg) = image.segment_at(b.start) {
        // (The offset in the section, not in the piece of it that `Image::set_unknown` left.)
        let section = image.section_start(b.start).unwrap_or(seg.addr);
        let _ = write!(
            o,
            ",\"section\":{},\"section_offset\":{}",
            json_str(&seg.name),
            b.start - section
        );
        if image.soft_bounds {
            let _ = write!(o, ",\"known_code\":{}", seg.exec);
        }
    }
    if let Some(r) = image.set_aside.iter().find(|r| b.start >= r.0 && b.start < r.1)
        && b.state == ByteState::SetAside
    {
        let _ = write!(o, ",\"why\":{}", json_str(&r.2));
    }
    if let Some((name, off)) = locate(image, b.start) {
        let _ = write!(o, ",\"symbol\":{},\"symbol_offset\":{off}", json_str(name));
    }
    o.push('}');
    o
}

/// Everything in one JSON document.  Addresses are numbers; for a relocatable object they
/// are positions in cverif's own layout, so each binary range also carries its section and
/// enclosing function with offsets.  `end` is exclusive, source line ranges are inclusive.
pub fn json(r: &Report, image: &Image, path: &str) -> String {
    let mut o = String::new();
    let _ = write!(
        o,
        "{{\n  \"format\": \"cverif-report\",\n  \"version\": 1,\n  \"binary\": {},\n",
        json_str(path)
    );
    let ct_only = r.data_issues.is_empty() && !r.funcs.iter().any(|f| matches!(f.status, Status::Mismatch(_)));
    let verdict = if r.has_mismatch() && ct_only {
        "ct-violation"
    } else if r.has_mismatch() {
        "mismatch"
    } else if !r.unmatched_only.is_empty() || !r.function_limit_errors.is_empty() {
        "incomplete selection"
    } else {
        "no difference found"
    };
    let _ = write!(
        o,
        "  \"verdict\": {},\n  \"score\": {:.1},\n",
        json_str(verdict),
        r.score()
    );
    let missing: Vec<_> = r.unmatched_only.iter().map(|s| json_str(s)).collect();
    let _ = writeln!(o, "  \"unmatched_only\": [{}],", missing.join(", "));
    if !r.function_limit_errors.is_empty() {
        let errors: Vec<_> = r.function_limit_errors.iter().map(|s| json_str(s)).collect();
        let _ = writeln!(o, "  \"function_limit_errors\": [{}],", errors.join(", "));
    }
    if !r.constant_time_not_selected.is_empty() {
        let apart: Vec<_> = r.constant_time_not_selected.iter().map(|s| json_str(s)).collect();
        let _ = writeln!(o, "  \"constant_time_not_selected\": [{}],", apart.join(", "));
    }
    let trusted: Vec<String> = (r.library_trusted.iter())
        .map(|(n, size)| format!("{{\"name\":{},\"size\":{size}}}", json_str(n)))
        .collect();
    let _ = writeln!(
        o,
        "  \"library_trusted\": [{}],\n  \"linker_stubs\": {},",
        trusted.join(","),
        r.veneers
    );
    let _ = writeln!(o, "  \"build\": {},", crate::detect::detect(image).json());
    if let Some(source) = &r.source_read_as {
        let _ = writeln!(o, "  \"source_read_as\": {},", json_str(source));
    }
    let _ = writeln!(o, "  \"aliasing\": {},", json_str(r.aliasing));
    if let Some(units) = &r.aliasing_untyped {
        let _ = writeln!(o, "  \"aliasing_untyped\": {},", json_str(units));
    }
    // Assumptions in force beyond the model's own, and the functions they were applied in.
    o.push_str("  \"assumptions\": [");
    if r.no_snan {
        let used: Vec<String> = r
            .funcs
            .iter()
            .filter(|f| f.no_snan)
            .map(|f| json_str(&f.name))
            .collect();
        let _ = write!(
            o,
            "{{\"name\":\"no-snan\",\"meaning\":\"floating-point inputs are not signalling NaNs\",\"functions\":[{}]}}",
            used.join(",")
        );
    }
    for (k, (name, meaning)) in r.source_assumptions.iter().enumerate() {
        if r.no_snan || k > 0 {
            o.push(',');
        }
        let _ = write!(o, "{{\"name\":{},\"meaning\":{}}}", json_str(name), json_str(meaning));
    }
    o.push_str("],\n");
    if let Some(sb) = image.static_base {
        let _ = writeln!(o, "  \"static_base\": {sb},");
    }
    let names = crate::explain::Names::new(image, None);
    o.push_str("  \"functions\": [");
    for (i, f) in r.funcs.iter().enumerate() {
        let _ = write!(
            o,
            "{}\n    {{\"name\":{},\"address\":{},\"size\":{},\"status\":{},\"detail\":{},\"paths\":{},\"undefined_paths\":{},\"ms\":{}",
            if i > 0 { "," } else { "" },
            json_str(&f.name),
            f.addr,
            f.size,
            json_str(&f.status.label().to_lowercase()),
            json_str(f.status.detail()),
            f.paths,
            f.undefined_paths,
            f.millis
        );
        if let Some(limits) = &f.limits {
            let _ = write!(
                o,
                ",\"limits\":{{\"max_steps\":{},\"max_depth\":{},\"max_paths\":{},\"work_limit\":{},\"time_limit\":{}}}",
                limits.max_steps,
                limits.max_depth,
                limits.max_paths,
                limits.work_limit,
                json_seconds(limits.time_limit)
            );
        }
        if f.cached {
            let _ = write!(o, ",\"cached\":true");
        }
        if f.not_started() {
            let _ = write!(o, ",\"not_started\":true");
        }
        assumes_json(&mut o, &f.assumes);
        if let Some(g) = &f.given {
            let _ = write!(o, ",\"given\":{}", json_str(g));
        }
        if f.assembly {
            let _ = write!(o, ",\"assembly\":true");
        }
        if let Some(what) = f.library {
            let _ = write!(o, ",\"library\":{}", json_str(what));
        }
        let _ = write!(o, ",\"unconditional\":{}", f.unconditional);
        modulo_json(&mut o, &f.modulo);
        if let Some(a) = &f.modular_attempt {
            let _ = write!(
                o,
                ",\"modular_attempt\":{{\"followed\":{},\"paths\":{},\"undefined_paths\":{},\"source_points\":{},\"binary_bytes\":{}",
                json_str(&a.followed),
                a.paths,
                a.undefined_paths,
                a.source_points,
                a.binary_bytes
            );
            modulo_json(&mut o, &a.modulo);
            assumes_json(&mut o, &a.assumes);
            if let Some(given) = &a.given {
                let _ = write!(o, ",\"given\":{}", json_str(given));
            }
            o.push('}');
        }
        if let Some(n) = &f.note {
            let _ = write!(o, ",\"note\":{}", json_str(n));
        }
        // A difference that lies outside what the calls of the function in the C sources pass.
        if matches!(f.status, Status::Mismatch(_))
            && let Some(calls) = &f.source_calls
        {
            let _ = write!(o, ",\"source_calls\":{{\"proved_for\":{}", json_str(&calls.proved_for));
            modulo_json(&mut o, &calls.modulo);
            assumes_json(&mut o, &calls.assumes);
            let _ = write!(o, ",\"note\":{}}}", json_str(&calls.text()));
        }
        if let Some(ct) = &f.constant_time {
            let _ = write!(
                o,
                ",\"constant_time\":{{\"claim\":{},\"note\":{},\"rests_on\":[",
                json_str(ct.claim),
                json_str(&ct.note)
            );
            for (j, (name, state)) in ct.rests_on.iter().enumerate() {
                let _ = write!(
                    o,
                    "{}{{\"name\":{},\"claim\":{}}}",
                    if j > 0 { "," } else { "" },
                    json_str(name),
                    json_str(state)
                );
            }
            o.push(']');
            if !ct.checked_for.is_empty() {
                let list: Vec<String> = ct.checked_for.iter().map(|c| json_str(c)).collect();
                let _ = write!(o, ",\"checked_for\":[{}]", list.join(","));
            }
            if !ct.not_reached.is_empty() {
                let list: Vec<String> = ct.not_reached.iter().map(|c| json_str(c)).collect();
                let _ = write!(o, ",\"callees_not_checked\":[{}]", list.join(","));
            }
            if !ct.fatal.is_empty() {
                let list: Vec<String> = ct.fatal.iter().map(|c| json_str(c)).collect();
                let _ = write!(o, ",\"unless_ends_in\":[{}]", list.join(","));
            }
            if !ct.assumed_public.is_empty() {
                let list: Vec<String> = ct.assumed_public.iter().map(|c| json_str(c)).collect();
                let _ = write!(o, ",\"assuming_public\":[{}]", list.join(","));
            }
            if !ct.assumed_public_return.is_empty() {
                let list: Vec<String> = ct.assumed_public_return.iter().map(|c| json_str(c)).collect();
                let _ = write!(o, ",\"public_return_of\":[{}]", list.join(","));
            }
            if !ct.used_words.is_empty() {
                let list: Vec<String> = ct
                    .used_words
                    .iter()
                    .map(|(n, a)| format!("{}:{a}", json_str(n)))
                    .collect();
                let _ = write!(o, ",\"public_return_word\":{{{}}}", list.join(","));
            }
            if let Some(v) = &ct.violation {
                let _ = write!(
                    o,
                    ",\"violation\":{{\"reason\":{},\"address\":{},\"witness\":{}",
                    json_str(&v.reason),
                    v.addr,
                    json_str(&v.witness)
                );
                if let Some((name, off)) = locate(image, v.addr) {
                    let _ = write!(o, ",\"symbol\":{},\"symbol_offset\":{off}", json_str(name));
                }
                if let Some((file, line)) = &ct.source {
                    let _ = write!(o, ",\"file\":{},\"line\":{line}", json_str(file));
                }
                o.push('}');
            }
            // Every violation of the function's own code (the first is `violation`), and every
            // callee given secrets that is not constant time.
            if !ct.violations.is_empty() {
                o.push_str(",\"violations\":[");
                for (j, (v, source)) in ct.violations.iter().enumerate() {
                    let _ = write!(
                        o,
                        "{}{{\"reason\":{},\"address\":{},\"witness\":{}",
                        if j > 0 { "," } else { "" },
                        json_str(&v.reason),
                        v.addr,
                        json_str(&v.witness)
                    );
                    if let Some((name, off)) = locate(image, v.addr) {
                        let _ = write!(o, ",\"symbol\":{},\"symbol_offset\":{off}", json_str(name));
                    }
                    if let Some((file, line)) = source {
                        let _ = write!(o, ",\"file\":{},\"line\":{line}", json_str(file));
                    }
                    o.push('}');
                }
                o.push(']');
            }
            if !ct.after_indirect.is_empty() {
                let list: Vec<String> = ct.after_indirect.iter().map(|n| json_str(n)).collect();
                let _ = write!(o, ",\"after_indirect\":[{}]", list.join(","));
            }
            if let Some(cut) = &ct.cut_short {
                let _ = write!(o, ",\"violations_cut_short\":{}", json_str(cut));
            }
            if !ct.callee_violations.is_empty() {
                o.push_str(",\"callee_violations\":[");
                for (j, (name, why)) in ct.callee_violations.iter().enumerate() {
                    let _ = write!(
                        o,
                        "{}{{\"name\":{},\"reason\":{}}}",
                        if j > 0 { "," } else { "" },
                        json_str(name),
                        json_str(why)
                    );
                }
                o.push(']');
            }
            o.push('}');
        }
        if !f.hazards.is_empty() {
            o.push_str(",\"hazards\":[");
            for (j, h) in f.hazards.iter().enumerate() {
                let _ = write!(
                    o,
                    "{}{{\"kind\":\"below-sp {}\",\"address\":{},\"size\":{}}}",
                    if j > 0 { "," } else { "" },
                    if h.write { "store" } else { "read" },
                    h.pc,
                    h.size
                );
            }
            o.push(']');
        }
        // Why the function is not proved: the goal, the path, both terms, the counterexample.
        if let Some(e) = f.detail.as_ref().and_then(|d| d.explanation.as_ref()) {
            let _ = write!(o, ",\"explanation\":{}", e.json(&names));
        }
        o.push('}');
    }
    o.push_str("\n  ],\n");
    if !r.skipped_sources.is_empty() {
        o.push_str("  \"skipped_sources\": [");
        for (i, (file, why)) in r.skipped_sources.iter().enumerate() {
            let _ = write!(
                o,
                "{}\n    {{\"path\":{},\"error\":{}}}",
                if i > 0 { "," } else { "" },
                json_str(file),
                json_str(why)
            );
        }
        o.push_str("\n  ],\n");
    }
    // Inline assembly that could be written in C.
    o.push_str("  \"asm_lints\": [");
    for (i, l) in r.asm_lints.iter().enumerate() {
        let insns: Vec<String> = l.insns.iter().map(|s| json_str(s)).collect();
        let _ = write!(
            o,
            "{}\n    {{\"file\":{},\"line\":{},\"function\":{},\"message\":\"inline asm could be written in C\",\"instructions\":[{}],\"suggestion\":{}}}",
            if i > 0 { "," } else { "" },
            json_str(&l.file),
            l.line,
            json_str(&l.func),
            insns.join(","),
            l.suggestion.as_deref().map_or("null".to_string(), json_str)
        );
    }
    o.push_str(if r.asm_lints.is_empty() { "],\n" } else { "\n  ],\n" });

    // Source side: per file, runs of lines in one state.
    let _ = write!(
        o,
        "  \"source\": {{\n    \"proved\": {},\n    \"total\": {},\n    \"files\": [",
        r.src.0, r.src.1
    );
    for (i, (file, lines)) in lines_by_file(r).into_iter().enumerate() {
        let (proved, total) = lines.values().fold((0, 0), |a, l| (a.0 + l.0, a.1 + l.1));
        let _ = write!(
            o,
            "{}\n      {{\"path\":{},\"proved\":{proved},\"total\":{total},\"ranges\":[",
            if i > 0 { "," } else { "" },
            json_str(file)
        );
        let mut runs: Vec<(u32, u32, &str)> = Vec::new();
        for (&line, &(p, t)) in &lines {
            let state = if p == t {
                "proved"
            } else if p == 0 {
                "unproved"
            } else {
                "partial"
            };
            match runs.last_mut() {
                Some(run) if run.2 == state => run.1 = line,
                _ => runs.push((line, line, state)),
            }
        }
        for (j, (a, b, state)) in runs.iter().enumerate() {
            let _ = write!(
                o,
                "{}\n        {{\"start_line\":{a},\"end_line\":{b},\"state\":\"{state}\"}}",
                if j > 0 { "," } else { "" }
            );
        }
        o.push_str("\n      ]}");
    }
    o.push_str("\n    ]\n  },\n");

    // Binary side.
    let _ = write!(
        o,
        "  \"binary_coverage\": {{\n    \"proved\": {},\n    \"total\": {},\n    \"constants\": {},\n    \"ranges\": [",
        r.bin.0, r.bin.1, r.bin_constants
    );
    for (i, b) in r.bin_ranges.iter().enumerate() {
        let _ = write!(o, "{}\n      {}", if i > 0 { "," } else { "" }, range_json(image, b));
    }
    o.push_str("\n    ]\n  },\n");

    let (objects, dirs) = coverage_tables(r, image);
    if !objects.is_empty() {
        o.push_str("  \"objects\": [");
        for (i, x) in objects.iter().enumerate() {
            let _ = write!(
                o,
                "{}\n    {{\"name\":{},\"directory\":{},\"has_source\":{},\"proved\":{},\"total\":{}}}",
                if i > 0 { "," } else { "" },
                json_str(&x.name),
                json_str(&x.dir),
                x.has_source,
                x.proved,
                x.total
            );
        }
        o.push_str("\n  ],\n  \"directories\": [");
        for (i, (d, proved, total, n)) in dirs.iter().enumerate() {
            let _ = write!(
                o,
                "{}\n    {{\"directory\":{},\"objects\":{n},\"proved\":{proved},\"total\":{total}}}",
                if i > 0 { "," } else { "" },
                json_str(d)
            );
        }
        o.push_str("\n  ],\n");
    }
    let _ = write!(o, "  \"data\": {{\"compared\": {}, \"issues\": [", r.data_checked);
    for (i, d) in r.data_issues.iter().enumerate() {
        let _ = write!(o, "{}{}", if i > 0 { "," } else { "" }, json_str(d));
    }
    o.push_str("], \"unverified\": [");
    for (i, d) in r.data_unverified.iter().enumerate() {
        let _ = write!(o, "{}{}", if i > 0 { "," } else { "" }, json_str(d));
    }
    o.push_str("]},\n  \"unreached_binary_functions\": [");
    for (i, (name, size)) in r.unmatched.iter().enumerate() {
        let _ = write!(
            o,
            "{}{{\"name\":{},\"size\":{size}}}",
            if i > 0 { "," } else { "" },
            json_str(name)
        );
    }
    o.push_str("],\n  \"source_functions_not_in_binary\": [");
    for (i, name) in r.absent.iter().enumerate() {
        let _ = write!(o, "{}{}", if i > 0 { "," } else { "" }, json_str(name));
    }
    let _ = write!(
        o,
        "],\n  \"source_points_not_in_binary\": {},\n  \"source_no_code\": [",
        r.absent_points
    );
    for (i, (f, l, func)) in r.src_no_code.iter().enumerate() {
        let _ = write!(
            o,
            "{}{{\"file\":{},\"line\":{l},\"function\":{}}}",
            if i > 0 { "," } else { "" },
            json_str(f),
            json_str(func)
        );
    }
    o.push_str("]\n}\n");
    o
}
