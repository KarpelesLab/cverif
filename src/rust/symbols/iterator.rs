//! Small iterator operations rustc can leave out of line for size.
//! Legacy names erase the concrete types. Recognising an exact path
//! permits following the instructions, with no assumption about the ABI.

pub(super) mod v0;

pub(super) fn legacy(symbol: &str) -> bool {
    let Some(rest) = symbol.strip_prefix("_ZN") else {
        return false;
    };
    let Some((path, _)) = rest.split_once("17h") else {
        return false;
    };
    if !super::legacy_hash(&rest[path.len()..]) {
        return false;
    }
    if let Some((owner, interface, method)) = implementation(path) {
        const CHARS: &str = "core..str..iter..Chars";
        const ITER: &str = "core..slice..iter..Iter$LT$T$GT$";
        const CHUNKS: &str = "core..slice..iter..ChunksExact$LT$T$GT$";
        const CHUNKS_MUT: &str = "core..slice..iter..ChunksExactMut$LT$T$GT$";
        const COPIED: &str = "core..iter..adapters..copied..Copied$LT$I$GT$";
        const MAP: &str = "core..iter..adapters..map..Map$LT$I$C$F$GT$";
        const REV: &str = "core..iter..adapters..rev..Rev$LT$I$GT$";
        const STEP: &str = "core..iter..adapters..step_by..StepBy$LT$I$GT$";
        const TAKE: &str = "core..iter..adapters..take..Take$LT$I$GT$";
        const SKIP: &str = "core..iter..adapters..skip..Skip$LT$I$GT$";
        const ZIP: &str = "core..iter..adapters..zip..Zip$LT$A$C$B$GT$";
        return match interface {
            "core..iter..traits..iterator..Iterator" => matches!(
                (owner, method),
                (ITER, "12is_sorted_by")
                    | (COPIED | MAP | REV, "4fold" | "8try_fold")
                    | (CHARS | COPIED | STEP | ZIP, "4next")
                    | (ITER | COPIED | STEP | REV | TAKE | SKIP, "3nth")
                    | (COPIED, "9size_hint")
                    | (COPIED | SKIP | CHUNKS | CHUNKS_MUT, "24__iterator_get_unchecked")
            ),
            "core..iter..traits..double_ended..DoubleEndedIterator" => matches!(
                (owner, method),
                (COPIED, "5rfold")
                    // (Of a zip where Rust 1.101 skips pairs from the back one by one.)
                    | (COPIED | MAP | SKIP | ZIP, "9next_back")
                    | (COPIED | MAP | SKIP | REV, "9try_rfold")
            ),
            "core..iter..traits..exact_size..ExactSizeIterator" => {
                matches!(owner, COPIED | MAP | REV) && method == "3len"
            }
            "core..iter..adapters..zip..ZipImpl$LT$A$C$B$GT$" => owner == ZIP && method == "3new",
            "core..iter..traits..iterator..Iterator..advance_by..SpecAdvanceBy" => {
                owner == "I" && method == "15spec_advance_by"
            }
            // (Rust 1.101 specializes the reverse direction the same way.)
            "core..iter..traits..double_ended..DoubleEndedIterator..advance_back_by..SpecAdvanceBackBy" => {
                owner == "I" && method == "20spec_advance_back_by"
            }
            "core..iter..range..RangeIteratorImpl" => {
                owner == "core..ops..range..Range$LT$T$GT$" && method == "8spec_nth"
            }
            "core..iter..traits..accum..Sum" | "core..iter..traits..accum..Sum$LT$$RF$u32$GT$" => {
                owner == "u32" && method == "3sum"
            }
            "core..iter..traits..accum..Product" => owner == "u32" && method == "7product",
            _ => false,
        };
    }
    matches!(
        path,
        "4core4iter5range101_$LT$impl$u20$core..iter..traits..iterator..Iterator$u20$for$u20$core..ops..range..Range$LT$A$GT$$GT$3nth"
            | "4core4iter6traits8iterator8Iterator12is_sorted_by"
            | "4core4iter6traits8iterator8Iterator3sum"
            | "4core4iter6traits8iterator8Iterator7product"
            | "4core4iter8adapters3zip16Zip$LT$A$C$B$GT$9super_nth"
            | "4core4iter8adapters3zip27TrustedRandomAccessNoCoerce4size"
            | "4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$12is_sorted_by"
            | "4core3ops8function5impls79_$LT$impl$u20$core..ops..function..FnMut$LT$A$GT$$u20$for$u20$$RF$mut$u20$F$GT$8call_mut"
            | "4core3ops8function5impls80_$LT$impl$u20$core..ops..function..FnOnce$LT$A$GT$$u20$for$u20$$RF$mut$u20$F$GT$9call_once"
    )
}

// One length-prefixed <Owner as Trait> component, followed by the
// entire encoded method. Both the owner and trait can contain generics.
fn implementation(path: &str) -> Option<(&str, &str, &str)> {
    let digits = path.bytes().take_while(u8::is_ascii_digit).count();
    if path.starts_with('0') {
        return None;
    }
    let len = path[..digits].parse::<usize>().ok()?;
    let (component, method) = path[digits..].split_at_checked(len)?;
    let (owner, interface) = component
        .strip_prefix("_$LT$")?
        .strip_suffix("$GT$")?
        .split_once("$u20$as$u20$")?;
    Some((owner, interface, method))
}

#[cfg(test)]
mod tests {
    use super::super::runtime_helper;

    fn symbol(owner: &str, method: &str) -> String {
        format!("_ZN{owner}{}{method}17ha1abaa35a76a92aeE", method.len())
    }

    fn method(ty: &str, interface: &str, method: &str) -> String {
        let owner = format!("_$LT${ty}$u20$as$u20${interface}$GT$");
        symbol(&format!("{}{owner}", owner.len()), method)
    }

    #[test]
    fn legacy_accumulators_require_the_exact_item_and_operation() {
        let sum = "core..iter..traits..accum..Sum";
        let by_ref = "core..iter..traits..accum..Sum$LT$$RF$u32$GT$";
        let product = "core..iter..traits..accum..Product";
        for (interface, op) in [(sum, "sum"), (by_ref, "sum"), (product, "product")] {
            let name = method("u32", interface, op);
            assert!(runtime_helper(&name), "{name}");
            assert!(runtime_helper(&symbol("4core4iter6traits8iterator8Iterator", op)));
            assert!(!runtime_helper(&name.replace("accum", "other")));
            assert!(!runtime_helper(&method("App", interface, op)));
            assert!(!runtime_helper(&method(
                "u32",
                interface,
                if op == "sum" { "product" } else { "sum" }
            )));
        }
        assert!(!runtime_helper(&method("u32", &by_ref.replace("u32", "u16"), "sum")));
    }

    #[test]
    fn legacy_reverse_and_zip_helpers_require_complete_paths() {
        let copied = "core..iter..adapters..copied..Copied$LT$I$GT$";
        let rev = "core..iter..adapters..rev..Rev$LT$I$GT$";
        let step = "core..iter..adapters..step_by..StepBy$LT$I$GT$";
        let take = "core..iter..adapters..take..Take$LT$I$GT$";
        let skip = "core..iter..adapters..skip..Skip$LT$I$GT$";
        let map = "core..iter..adapters..map..Map$LT$I$C$F$GT$";
        let zip = "core..iter..adapters..zip..Zip$LT$A$C$B$GT$";
        let forward = "core..iter..traits..iterator..Iterator";
        let reverse = "core..iter..traits..double_ended..DoubleEndedIterator";
        let size = "core..iter..traits..exact_size..ExactSizeIterator";
        let zip_impl = "core..iter..adapters..zip..ZipImpl$LT$A$C$B$GT$";
        let advance = "core..iter..traits..iterator..Iterator..advance_by..SpecAdvanceBy";
        let advance_back = "core..iter..traits..double_ended..DoubleEndedIterator..advance_back_by..SpecAdvanceBackBy";
        for (ty, interface, op) in [
            (
                "core..ops..range..Range$LT$T$GT$",
                "core..iter..range..RangeIteratorImpl",
                "spec_nth",
            ),
            (copied, forward, "nth"),
            (rev, forward, "nth"),
            (skip, forward, "nth"),
            (take, forward, "nth"),
            (step, forward, "nth"),
            (step, forward, "next"),
            (copied, forward, "size_hint"),
            (copied, forward, "__iterator_get_unchecked"),
            (skip, forward, "__iterator_get_unchecked"),
            (
                "core..slice..iter..ChunksExact$LT$T$GT$",
                forward,
                "__iterator_get_unchecked",
            ),
            (
                "core..slice..iter..ChunksExactMut$LT$T$GT$",
                forward,
                "__iterator_get_unchecked",
            ),
            (zip, forward, "next"),
            (copied, reverse, "rfold"),
            (map, reverse, "next_back"),
            (zip, reverse, "next_back"),
            (rev, reverse, "try_rfold"),
            (skip, reverse, "try_rfold"),
            (map, size, "len"),
            (zip, zip_impl, "new"),
            ("I", advance, "spec_advance_by"),
            ("I", advance_back, "spec_advance_back_by"),
        ] {
            let name = method(ty, interface, op);
            assert!(runtime_helper(&name), "{name}");
            assert!(!runtime_helper(&method("other", interface, op)));
            assert!(!runtime_helper(&method(ty, &interface.replace("core", "user"), op)));
            assert!(!runtime_helper(&method(ty, interface, "other")));
            assert!(!runtime_helper(&name.replacen("$GT$", "$LT$", 1)));
        }
        // Each direction specializes through the trait of its own method.
        assert!(!runtime_helper(&method("I", advance, "spec_advance_back_by")));
        assert!(!runtime_helper(&method("I", advance_back, "spec_advance_by")));
        assert!(!runtime_helper(&method(
            "I",
            &advance_back.replace("advance_back_by..", "advance_by.."),
            "spec_advance_back_by"
        )));
        assert!(!runtime_helper(&method(
            "I",
            &advance_back.replace("double_ended..DoubleEndedIterator", "iterator..Iterator"),
            "spec_advance_back_by"
        )));
        assert!(!runtime_helper(&method(copied, forward, "rfold")));
        assert!(!runtime_helper(&method(copied, reverse, "fold")));
        assert!(!runtime_helper(&method(zip, size, "len")));
        assert!(!runtime_helper(&method(map, zip_impl, "new")));
        for (owner, op) in [
            ("4core4iter8adapters3zip16Zip$LT$A$C$B$GT$", "super_nth"),
            ("4core4iter8adapters3zip27TrustedRandomAccessNoCoerce", "size"),
        ] {
            assert!(runtime_helper(&symbol(owner, op)));
            assert!(!runtime_helper(&symbol(&owner.replace("3zip", "3map"), op)));
            assert!(!runtime_helper(&symbol(owner, "next")));
        }
    }

    #[test]
    fn legacy_iterator_owners_constrain_the_method() {
        let iter = "core..slice..iter..Iter$LT$T$GT$";
        let map = "core..iter..adapters..map..Map$LT$I$C$F$GT$";
        let rev = "core..iter..adapters..rev..Rev$LT$I$GT$";
        let copied = "core..iter..adapters..copied..Copied$LT$I$GT$";
        for ty in [iter, map, rev, copied] {
            for op in ["fold", "try_fold", "next", "nth", "is_sorted_by", "last"] {
                let name = method(ty, "core..iter..traits..iterator..Iterator", op);
                let expected = match op {
                    "is_sorted_by" => ty == iter,
                    "fold" | "try_fold" => ty != iter,
                    "next" => ty == copied,
                    "nth" => ty == iter || ty == copied || ty == rev,
                    _ => false,
                };
                assert_eq!(runtime_helper(&name), expected, "{name}");
                assert!(!runtime_helper(&name.replace("core", "user")));
                assert!(!runtime_helper(&name.replace("Iterator", "NotATrait")));
                assert!(!runtime_helper(&name.replace("_ZN", "_ZN0")));
                assert!(!runtime_helper(&name.replace("17ha", "17hx")));
                assert!(!runtime_helper(&name[..name.len() - 1]));
                assert!(!runtime_helper(&format!("{name}.llvm")));
            }
        }
    }

    #[test]
    fn legacy_sorted_and_callback_helpers_require_complete_paths() {
        let slice = "4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$";
        let interface = "4core4iter6traits8iterator8Iterator";
        let callback = |name: &str| {
            let owner = format!("_$LT$impl$u20$core..ops..function..{name}$LT$A$GT$$u20$for$u20$$RF$mut$u20$F$GT$");
            format!("4core3ops8function5impls{}{owner}", owner.len())
        };
        let (by_mut, once) = (callback("FnMut"), callback("FnOnce"));
        for (owner, method) in [
            (slice, "is_sorted_by"),
            (interface, "is_sorted_by"),
            (&by_mut, "call_mut"),
            (&once, "call_once"),
        ] {
            let name = symbol(owner, method);
            assert!(runtime_helper(&name), "{name}");
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("17h", "16h")));
            assert!(!runtime_helper(&symbol(owner, "other")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        assert!(!runtime_helper(&symbol(&by_mut, "call_once")));
        assert!(!runtime_helper(&symbol(&once, "call_mut")));
        assert!(!runtime_helper(&symbol(
            &once.replace("$RF$mut", "$RF$ref"),
            "call_once"
        )));
        assert!(!runtime_helper(&symbol(slice, "is_sorted")));
    }
}
