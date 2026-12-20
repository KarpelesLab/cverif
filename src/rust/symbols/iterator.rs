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
    // Match the encoded lengths as well as the names. Only Copied's
    // next is needed here. The other adapters supply folds.
    if let Some((owner, method)) = path.split_once("$u20$as$u20$core..iter..traits..iterator..Iterator$GT$") {
        return match owner {
            "91_$LT$core..slice..iter..Iter$LT$T$GT$" => method == "12is_sorted_by",
            "104_$LT$core..iter..adapters..copied..Copied$LT$I$GT$" => {
                matches!(method, "4next" | "4fold" | "8try_fold")
            }
            "102_$LT$core..iter..adapters..map..Map$LT$I$C$F$GT$"
            | "98_$LT$core..iter..adapters..rev..Rev$LT$I$GT$" => matches!(method, "4fold" | "8try_fold"),
            _ => false,
        };
    }
    matches!(
        path,
        "4core4iter6traits8iterator8Iterator12is_sorted_by"
            | "4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$12is_sorted_by"
            | "4core3ops8function5impls79_$LT$impl$u20$core..ops..function..FnMut$LT$A$GT$$u20$for$u20$$RF$mut$u20$F$GT$8call_mut"
            | "4core3ops8function5impls80_$LT$impl$u20$core..ops..function..FnOnce$LT$A$GT$$u20$for$u20$$RF$mut$u20$F$GT$9call_once"
    )
}

#[cfg(test)]
mod tests {
    use super::super::runtime_helper;

    fn symbol(owner: &str, method: &str) -> String {
        format!("_ZN{owner}{}{method}17ha1abaa35a76a92aeE", method.len())
    }

    #[test]
    fn legacy_iterator_owners_constrain_the_method() {
        let iter = "core..slice..iter..Iter$LT$T$GT$";
        let map = "core..iter..adapters..map..Map$LT$I$C$F$GT$";
        let rev = "core..iter..adapters..rev..Rev$LT$I$GT$";
        let copied = "core..iter..adapters..copied..Copied$LT$I$GT$";
        for ty in [iter, map, rev, copied] {
            let owner = format!("_$LT${ty}$u20$as$u20$core..iter..traits..iterator..Iterator$GT$");
            let owner = format!("{}{owner}", owner.len());
            for method in ["fold", "try_fold", "next", "is_sorted_by", "last"] {
                let name = symbol(&owner, method);
                let expected = match method {
                    "is_sorted_by" => ty == iter,
                    "fold" | "try_fold" => ty != iter,
                    "next" => ty == copied,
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
