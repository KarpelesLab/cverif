//! Outlined iterator methods can carry several nested adapter types and
//! closure arguments. Parse the v0 subset they use into a table of completed
//! nodes. A backreference reuses an index, never an expanded path or type.
//! This only chooses which calls to follow. No symbol supplies a contract.

use super::super::V0;
use std::collections::HashMap;

type Id = usize;

enum Node<'s> {
    Root(&'s str),
    Module(Id, &'s str),
    Function(Id, &'s str),
    Closure(Id),
    Impl {
        module: Option<Id>,
        owner: Id,
        interface: Option<Id>,
    },
    Instance(Id, Vec<Id>),
    Slice(Id),
    Scalar(u8),
    Shared(Id),
    Mutable,
    Placeholder,
    Tuple,
}

#[derive(Default)]
struct Graph<'s> {
    offsets: HashMap<usize, Id>,
    nodes: Vec<Node<'s>>,
}

impl<'s> Graph<'s> {
    fn read(&mut self, v: &mut V0<'s>, depth: usize) -> Option<Id> {
        if depth > 64 || self.nodes.len() >= 512 {
            return None;
        }
        let start = v.size - v.rest.len();
        if v.eat("B") {
            return self.offsets.get(&v.number()?).copied();
        }
        let mut child = |v: &mut V0<'s>| self.read(v, depth + 1);
        let node = if v.eat("C") {
            if v.eat("s") {
                v.number()?;
            }
            Node::Root(v.ident()?)
        } else if v.eat("Nt") {
            Node::Module(child(v)?, v.ident()?)
        } else if v.eat("Nv") {
            Node::Function(child(v)?, v.ident()?)
        } else if v.eat("NC") {
            let parent = child(v)?;
            if !matches!(
                self.nodes[self.instance(parent).0],
                Node::Function(..) | Node::Closure(_)
            ) {
                return None;
            }
            if v.eat("s") {
                v.number()?;
            }
            if !v.eat("0") {
                return None;
            }
            Node::Closure(parent)
        } else if v.eat("I") {
            let base = child(v)?;
            let mut args = vec![child(v)?];
            while !v.eat("E") {
                if args.len() >= 32 {
                    return None;
                }
                args.push(child(v)?);
            }
            Node::Instance(base, args)
        } else if v.rest.starts_with(['X', 'Y', 'M']) {
            let kind = v.rest.as_bytes()[0];
            v.rest = &v.rest[1..];
            let module = if kind == b'Y' {
                None
            } else {
                if v.eat("s") {
                    v.number()?;
                }
                Some(child(v)?)
            };
            let owner = child(v)?;
            let interface = if kind == b'M' { None } else { Some(child(v)?) };
            Node::Impl {
                module,
                owner,
                interface,
            }
        } else if v.eat("T") {
            while !v.eat("E") {
                child(v)?;
            }
            Node::Tuple
        } else if v.eat("S") {
            Node::Slice(child(v)?)
        } else if v.eat("R") {
            Node::Shared(child(v)?)
        } else if v.eat("Q") {
            child(v)?;
            Node::Mutable
        } else if v.eat("p") {
            // A nested callback can name an unspecialized adapter.
            Node::Placeholder
        } else {
            let tag = *v.rest.as_bytes().first()?;
            if !v.eat("u") {
                v.scalar(false)?;
            }
            Node::Scalar(tag)
        };
        let id = self.nodes.len();
        self.nodes.push(node);
        self.offsets.insert(start, id);
        Some(id)
    }

    fn path(&self, mut id: Id, path: &str) -> bool {
        for component in path.rsplit("::") {
            if component == "core" {
                return matches!(self.nodes[id], Node::Root("core"));
            }
            match self.nodes[id] {
                Node::Module(parent, name) if name == component => id = parent,
                _ => return false,
            }
        }
        false
    }

    fn instance(&self, id: Id) -> (Id, &[Id]) {
        match &self.nodes[id] {
            Node::Instance(base, args) => (*base, args),
            _ => (id, &[]),
        }
    }

    /// Check each link in the receiver chain, including the defining
    /// module of the outer impl when the symbol names one.
    fn iterator(&self, owner: Id, mut module: Option<Id>) -> bool {
        let mut pending = vec![owner];
        // A zip can refer to the same adapter chain on both sides.
        let mut visited = vec![false; self.nodes.len()];
        while let Some(id) = pending.pop() {
            if std::mem::replace(&mut visited[id], true) {
                continue;
            }
            let (base, args) = self.instance(id);
            let Node::Module(parent, name) = self.nodes[base] else {
                return false;
            };
            if module.take().is_some_and(|m| m != parent) {
                return false;
            }
            let path = match (name, args) {
                ("Iter" | "IterMut" | "ChunksExact" | "ChunksExactMut", [elem])
                    if matches!(self.nodes[*elem], Node::Scalar(_)) =>
                {
                    "core::slice::iter"
                }
                ("Range" | "RangeInclusive", [elem]) if matches!(self.nodes[*elem], Node::Scalar(_)) => {
                    "core::ops::range"
                }
                ("Zip", [a, b]) => {
                    pending.extend([*a, *b]);
                    "core::iter::adapters::zip"
                }
                (_, [inner]) => {
                    pending.push(*inner);
                    match name {
                        "Rev" => "core::iter::adapters::rev",
                        "Copied" => "core::iter::adapters::copied",
                        "Skip" => "core::iter::adapters::skip",
                        "StepBy" => "core::iter::adapters::step_by",
                        "Take" => "core::iter::adapters::take",
                        "Enumerate" => "core::iter::adapters::enumerate",
                        _ => return false,
                    }
                }
                (_, [inner, key]) if matches!(self.nodes[*key], Node::Closure(_)) => {
                    pending.push(*inner);
                    match name {
                        "Map" => "core::iter::adapters::map",
                        "Filter" => "core::iter::adapters::filter",
                        "FilterMap" => "core::iter::adapters::filter_map",
                        "Inspect" => "core::iter::adapters::inspect",
                        "SkipWhile" => "core::iter::adapters::skip_while",
                        "TakeWhile" => "core::iter::adapters::take_while",
                        "MapWhile" => "core::iter::adapters::map_while",
                        _ => return false,
                    }
                }
                _ => return false,
            };
            if !self.path(parent, path) {
                return false;
            }
        }
        true
    }

    fn accumulator(&self, owner: Id, interface: Id, method: &str, args: &[Id]) -> bool {
        let (base, params) = self.instance(interface);
        let Node::Scalar(ty) = self.nodes[owner] else {
            return false;
        };
        if matches!(ty, b'b' | b'c' | b'u') {
            return false;
        }
        let [input] = args else { return false };
        let expected = match method {
            "sum" => "core::iter::traits::accum::Sum",
            "product" => "core::iter::traits::accum::Product",
            _ => return false,
        };
        // The borrowed implementation names its scalar type a second time.
        let compatible = match params {
            [] => true,
            [r] => {
                matches!(self.nodes[*r], Node::Shared(item) if matches!(self.nodes[item], Node::Scalar(other) if other == ty))
            }
            _ => false,
        };
        compatible && self.path(base, expected) && self.iterator(*input, None)
    }

    fn helper(&self, id: Id) -> bool {
        // partition_point may outline the closure which turns its
        // predicate into a comparison for binary_search_by.
        let id = if let Node::Closure(parent) = self.nodes[id] {
            if !matches!(
                self.nodes[self.instance(parent).0],
                Node::Function(_, "partition_point")
            ) {
                return false;
            }
            parent
        } else {
            id
        };
        let (function, args) = self.instance(id);
        let Node::Function(implementation, name) = self.nodes[function] else {
            return false;
        };
        let Node::Impl {
            module,
            owner,
            interface,
        } = self.nodes[implementation]
        else {
            return false;
        };
        let Some(interface) = interface else {
            if name == "super_nth" && args.is_empty() {
                return module.is_some_and(|m| self.path(m, "core::iter::adapters::zip"))
                    && self.iterator(owner, module);
            }
            return module.is_some_and(|m| self.path(m, "core::slice"))
                && matches!(self.nodes[owner], Node::Slice(elem) if matches!(self.nodes[elem], Node::Scalar(_)))
                && matches!((name, args), ("is_sorted_by" | "partition_point" | "fill_with", [call]) if matches!(self.nodes[*call], Node::Closure(_)));
        };
        if module.is_some_and(|m| self.path(m, "core::iter::traits::accum")) {
            return self.accumulator(owner, interface, name, args);
        }
        // Chars is a concrete type. Only follow its forward step.
        if let Node::Module(parent, "Chars") = self.nodes[owner] {
            return Some(parent) == module
                && self.path(parent, "core::str::iter")
                && self.path(interface, "core::iter::traits::iterator::Iterator")
                && name == "next"
                && args.is_empty();
        }
        // The trait a default method specializes through is local to that
        // method: advance_by from the start, and since Rust 1.101
        // advance_back_by from the end. Each belongs to its own trait.
        let specialized = match name {
            "spec_advance_by" => Some(("SpecAdvanceBy", "advance_by", "core::iter::traits::iterator::Iterator")),
            "spec_advance_back_by" => Some((
                "SpecAdvanceBackBy",
                "advance_back_by",
                "core::iter::traits::double_ended::DoubleEndedIterator",
            )),
            _ => None,
        };
        if let Some((helper, method, path)) = specialized
            && args.is_empty()
        {
            return matches!(self.nodes[interface], Node::Module(parent, local)
                if local == helper && Some(parent) == module && matches!(self.nodes[parent], Node::Function(tr, of)
                    if of == method && self.path(tr, path)))
                && self.iterator(owner, None);
        }
        // The range itself lives under ops, while its iterator impls
        // live under iter. Check both modules and the exact trait
        // method. The usual adapter check requires a common module.
        if module.is_some_and(|m| self.path(m, "core::iter::range")) {
            let (range, params) = self.instance(owner);
            return args.is_empty()
                && self.path(range, "core::ops::range::Range")
                && matches!(params, [ty] if matches!(self.nodes[*ty], Node::Scalar(b'j')))
                && match name {
                    "nth" => self.path(interface, "core::iter::traits::iterator::Iterator"),
                    "spec_nth" => self.path(interface, "core::iter::range::RangeIteratorImpl"),
                    _ => false,
                };
        }
        if !self.iterator(owner, module) {
            return false;
        }
        if name == "size" && args.is_empty() && module.is_none() {
            return self.path(interface, "core::iter::adapters::zip::TrustedRandomAccessNoCoerce");
        }
        if name == "new" && args.is_empty() && module.is_some() {
            // ZipImpl<A, B> must use the same two adapters as Zip<A, B>.
            let (zip, inputs) = self.instance(owner);
            let (implementation, params) = self.instance(interface);
            return self.path(zip, "core::iter::adapters::zip::Zip")
                && self.path(implementation, "core::iter::adapters::zip::ZipImpl")
                && inputs == params;
        }
        let callback = |call: Id| matches!(self.nodes[self.instance(call).0], Node::Closure(_) | Node::Function(..));
        if self.path(interface, "core::iter::traits::double_ended::DoubleEndedIterator") && module.is_some() {
            return match (name, args) {
                ("next_back", []) => true,
                ("rfold", [_, call]) | ("try_rfold", [_, call, _]) => callback(*call),
                _ => false,
            };
        }
        if !self.path(interface, "core::iter::traits::iterator::Iterator") {
            return false;
        }
        match (name, args) {
            ("is_sorted_by", [compare]) => {
                let Node::Closure(parent) = self.nodes[*compare] else {
                    return false;
                };
                if module.is_some() {
                    return matches!(self.nodes[parent], Node::Function(..));
                }
                // The default is_sorted passes its own comparator to
                // is_sorted_by for this same receiver and trait.
                let Node::Function(base, "is_sorted") = self.nodes[parent] else {
                    return false;
                };
                matches!(self.nodes[base], Node::Impl { module: None, owner: this, interface: Some(tr) } if this == owner && tr == interface)
            }
            ("next" | "nth" | "__iterator_get_unchecked", []) => module.is_some(),
            ("fold", [_, call]) | ("try_fold", [_, call, _]) => module.is_some() && callback(*call),
            _ => false,
        }
    }
}

pub(in crate::rust::symbols) fn matches(symbol: &str) -> bool {
    fn parse(s: &str) -> Option<bool> {
        let mut v = V0::new(s);
        let mut graph = Graph::default();
        let id = graph.read(&mut v, 0)?;
        if !v.rest.is_empty() {
            let caller = graph.read(&mut v, 0)?;
            if !matches!(graph.nodes[caller], Node::Root(_)) {
                return None;
            }
        }
        Some(v.rest.is_empty() && graph.helper(id))
    }
    (symbol.starts_with("INv")
        || symbol.starts_with("NvX")
        || symbol.starts_with("NvY")
        || symbol.starts_with("NvM")
        || symbol.starts_with("NCINvM"))
        && (symbol.contains("4iter")
            || symbol.contains("12is_sorted_by")
            || symbol.contains("15partition_point")
            || symbol.contains("9fill_with"))
        && parse(symbol) == Some(true)
}

#[cfg(test)]
mod tests {
    use crate::rust::symbols::runtime_helper;

    #[test]
    fn chars_next_requires_the_string_iterator_impl() {
        let next = "_RNvXNtNtCsa1AXmk2theO_4core3str4iterNtB2_5CharsNtNtNtNtB6_4iter6traits8iterator8Iterator4next";
        let local = format!("{next}Cs31NBDOruuO6_7example");
        let legacy = "_ZN81_$LT$core..str..iter..Chars$u20$as$u20$core..iter..traits..iterator..Iterator$GT$4next17h0557458b05ccd2e3E";
        for name in [next, &local, legacy] {
            assert!(runtime_helper(name), "{name}");
            for bad in [
                name.replace("core", "user"),
                name.replace("str", "app"),
                name.replace("Chars", "Bytes"),
                name.replace("traits", "others"),
                name.replace("Iterator", "Consumer"),
                name.replace("4next", "3nth"),
                format!("{name}.llvm"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        for bad in [
            next.replace("B2_", "B4_"),
            next.replace("B6_", "B2_"),
            next.replace("NtB2_5Chars", "INtB2_5CharshE"),
            // Adding the generic marker shifts both backreferences.
            format!("_RI{}hE", next[2..].replace("B2_", "B3_").replace("B6_", "B7_")),
            format!("{next}B2_"),
            legacy.replace("_ZN81", "_ZN80"),
            legacy.replace("17h0", "17hx"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn range_nth_checks_both_modules_and_the_trait() {
        let nth = concat!(
            "_RNvXs4_NtNtCsa1AXmk2theO_4core4iter5rangeINtNtNtB9_3ops5range5RangejE",
            "NtNtNtB7_6traits8iterator8Iterator3nthC3app"
        );
        let spec = concat!(
            "_RNvXs3_NtNtCsa1AXmk2theO_4core4iter5rangeINtNtNtB9_3ops5range5RangejE",
            "NtB5_17RangeIteratorImpl8spec_nthC3app"
        );
        for name in [nth, spec] {
            assert!(runtime_helper(name), "{name}");
            for bad in [
                name.replace("4iter5range", "4iter5other"),
                name.replace("3ops5range", "3ops5other"),
                name.replace("5Rangej", "5Rangeb"),
                name.replace("Iterator", "NotAType"),
                name.replace("4core", "4user"),
                format!("{name}.bad"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        assert!(!runtime_helper(&spec.replace("8spec_nth", "3nth")));
        assert!(!runtime_helper(&nth.replace("3nth", "8spec_nth")));
    }

    #[test]
    fn step_by_checks_the_impl_and_nested_receiver() {
        let nth = concat!(
            "_RNvXs_NtNtNtCsa1AXmk2theO_4core4iter8adapters7step_byINtB4_6StepBy",
            "INtNtB6_3rev3RevINtNtB6_4take4TakeINtNtNtBa_3ops5range5RangejEEEE",
            "NtNtNtB8_6traits8iterator8Iterator3nthCseSOMhucOxPv_5probe"
        );
        assert!(runtime_helper(nth));
        assert!(runtime_helper(&nth.replace("3nth", "4next")));
        for bad in [
            nth.replace("7step_by", "7take_by"),
            nth.replace("6StepBy", "6TakeBy"),
            nth.replace("4Take", "4Fake"),
            nth.replace("5Range", "5Other"),
            nth.replace("3nth", "3add"),
            format!("{nth}.bad"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn fill_with_helpers_require_a_slice_and_a_complete_callback() {
        let fill = "_RINvMNtCs77lLW6x7EPN_4core5sliceSm9fill_withNCNvCsjFKpBQnPn3V_5probe5alias0EBK_";
        let legacy = "_ZN4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$9fill_with17h3f2cbed6cacbdc8dE";
        for name in [fill, legacy] {
            assert!(runtime_helper(name));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("5slice", "5words")));
            assert!(!runtime_helper(&name.replace("9fill_with", "9fill_more")));
            assert!(!runtime_helper(&format!("{name}.bad")));
        }
        assert!(!runtime_helper(&fill.replace("5sliceSm", "5sliceRm")));
        assert!(!runtime_helper(&fill.replace("NCNv", "NtNv")));
    }

    #[test]
    fn partition_helpers_require_a_slice_and_a_complete_callback() {
        let plain = "_RINvMNtCs77lLW6x7EPN_4core5sliceSm15partition_pointNCNvCs2tOB2mDkLXW_11rust_search5calls0EBR_";
        let call = "_RNCINvMNtCs77lLW6x7EPN_4core5sliceSm15partition_pointNCNvCs2tOB2mDkLXW_11rust_search5calls0E0BT_";
        let legacy = "_ZN4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$15partition_point17h3f2cbed6cacbdc8dE";
        let nested = legacy.replace("17h", "28_$u7b$$u7b$closure$u7d$$u7d$17h");
        for name in [plain, call, legacy, &nested] {
            assert!(runtime_helper(name), "{name}");
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("5slice", "5words")));
            assert!(!runtime_helper(&name.replace("15partition_point", "15partition_other")));
            assert!(!runtime_helper(&format!("{name}.bad")));
        }
        assert!(!runtime_helper(&call.replace("5sliceSm", "5sliceRm")));
        assert!(!runtime_helper(&plain.replace("NCNv", "NtNv")));
        assert!(!runtime_helper(&nested.replace("closure", "another")));
    }

    #[test]
    fn accumulators_check_method_trait_and_borrowed_item() {
        let sum = concat!(
            "_RINvXsA_NtNtNtCs77lLW6x7EPN_4core4iter6traits5accummINtB6_3SumRmE",
            "3sumINtNtNtBc_5slice4iter4ItermEECsdFra4Yrmebh_13rust_iterator"
        );
        let product = concat!(
            "_RINvXsz_NtNtNtCs77lLW6x7EPN_4core4iter6traits5accummNtB6_7Product7product",
            "INtNtNtBa_8adapters6copied6CopiedINtNtNtBc_5slice4iter4ItermEEECsdFra4Yrmebh_13rust_iterator"
        );
        assert!(runtime_helper(sum));
        assert!(runtime_helper(product));
        for bad in [
            sum.replace("3sum", "7product"),
            sum.replace("Rm", "Rt"),
            sum.replace("Rm", "Qm"),
            sum.replace("B6_", "B_"),
            sum.replace("5accum", "5other"),
            product.replace("7Product", "3Sum"),
            product.replace("accumm", "accumb"),
            product.replace("6Copied", "6Custom"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn reverse_and_zip_helpers_require_the_correct_trait_and_inputs() {
        let reverse = concat!(
            "_RNvXs0_NtNtNtCs77lLW6x7EPN_4core4iter8adapters6copiedINtB5_6CopiedINtNtNtBb_5slice4iter",
            "4ItermEENtNtNtB9_6traits12double_ended19DoubleEndedIterator9next_backCshbYTySOMSsP_15rust_zip_inputs"
        );
        let zip = concat!(
            "_RNvXs_NtNtNtCs77lLW6x7EPN_4core4iter8adapters3zipINtB4_3ZipINtNtNtBa_5slice4iter",
            "4ItermEBV_ENtNtNtB8_6traits8iterator8Iterator4nextCs8i94aR7NH20_26rust_iterator_pair_lookups"
        );
        assert!(runtime_helper(reverse));
        assert!(runtime_helper(zip));
        for bad in [
            reverse.replace("9next_back", "4next"),
            reverse.replace("12double_ended19DoubleEndedIterator", "8iterator8Iterator"),
            zip.replace("BV_", "B4_"),
            zip.replace("BV_", "BW_"),
            zip.replace("BV_", ""),
            zip.replace("4next", "9next_back"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn advance_helpers_belong_to_the_method_and_trait_of_their_direction() {
        let forward = concat!(
            "_RNvXs_NvNtNtNtNtCs77lLW6x7EPN_4core4iter6traits8iterator8Iterator10advance_by",
            "INtNtNtBc_8adapters3map3MapINtNtNtBe_5slice4iter4ItermENCNvCsdFra4Yrmebh_13rust_iterator",
            "11stepped_map0ENtB4_13SpecAdvanceBy15spec_advance_byB2a_"
        );
        // Rust 1.101 specializes advance_back_by as well.
        let map = concat!(
            "_RNvXs_NvNtNtNtNtCsa1AXmk2theO_4core4iter6traits12double_ended19DoubleEndedIterator15advance_back_by",
            "INtNtNtBc_8adapters3map3MapINtNtNtBe_5slice4iter4ItermENCNvCs73jrtIbMro3_13rust_iterator",
            "11mapped_back0ENtB4_17SpecAdvanceBackBy20spec_advance_back_byB2w_"
        );
        let zip = concat!(
            "_RNvXs_NvNtNtNtNtCsa1AXmk2theO_4core4iter6traits12double_ended19DoubleEndedIterator15advance_back_by",
            "INtNtNtBc_8adapters3zip3ZipINtNtNtBe_5slice4iter4ItermEB20_ENtB4_17SpecAdvanceBackBy",
            "20spec_advance_back_byCs4q7sHofzWXU_26rust_iterator_pair_lookups"
        );
        let inspect = concat!(
            "_RNvXs_NvNtNtNtNtCsa1AXmk2theO_4core4iter6traits12double_ended19DoubleEndedIterator15advance_back_by",
            "INtNtNtBc_8adapters7inspect7InspectINtNtB1E_9enumerate9EnumerateINtNtNtBe_5slice4iter4ItermEE",
            "NCNvCs4q7sHofzWXU_26rust_iterator_pair_lookups17reverse_callbacks0ENtB4_17SpecAdvanceBackBy",
            "20spec_advance_back_byB38_"
        );
        for name in [forward, map, zip, inspect] {
            assert!(runtime_helper(name), "{name}");
            for bad in [
                name.replace("4core", "4user"),
                name.replace("6traits", "6others"),
                // The trait is local to the method, not a module of core.
                name.replace("NtB4_1", "NtBc_1"),
                name.replace("NtB4_1", "NtBe_1"),
                name.replace("5slice4iter4Iterm", "5slice4iter4Walkm"),
                name.replace("5slice4iter4Iterm", "5slice4iter4IterRm"),
                format!("{name}.llvm"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        for name in [map, zip, inspect] {
            for bad in [
                name.replace("19DoubleEndedIterator", "19DoubleEndedIteratox"),
                name.replace("15advance_back_by", "15advance_back_bx"),
                name.replace("17SpecAdvanceBackBy", "17SpecAdvanceBackBx"),
                name.replace("20spec_advance_back_by", "20spec_advance_back_bx"),
                // The names of one direction under the trait of the other.
                name.replace(
                    "17SpecAdvanceBackBy20spec_advance_back_by",
                    "13SpecAdvanceBy15spec_advance_by",
                ),
                name.replace("20spec_advance_back_by", "15spec_advance_by"),
                name.replace("17SpecAdvanceBackBy", "13SpecAdvanceBy"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        for bad in [
            forward.replace("8Iterator10advance_by", "8Iterator10advance_bx"),
            forward.replace("13SpecAdvanceBy", "13SpecAdvanceBx"),
            forward.replace("15spec_advance_by", "15spec_advance_bx"),
            forward.replace(
                "13SpecAdvanceBy15spec_advance_by",
                "17SpecAdvanceBackBy20spec_advance_back_by",
            ),
            map.replace("3map3Map", "3map3Mop"),
            zip.replace("B20_", "B4_"),
            inspect.replace("9Enumerate", "9Enumerato"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn chunk_helpers_check_the_zip_inputs_and_trait() {
        let new = concat!(
            "_RNvXs3_NtNtNtCs77lLW6x7EPN_4core4iter8adapters3zipINtB5_3ZipINtNtNtBb_5slice4iter",
            "4ItermEINtBZ_14ChunksExactMuthEEINtB5_7ZipImplBW_B1o_E3newC3app"
        );
        let size = concat!(
            "_RNvYINtNtNtCs77lLW6x7EPN_4core5slice4iter14ChunksExactMuthE",
            "NtNtNtNtB9_4iter8adapters3zip27TrustedRandomAccessNoCoerce4sizeC3app"
        );
        let get = concat!(
            "_RNvXs1y_NtNtCs77lLW6x7EPN_4core5slice4iterINtB6_14ChunksExactMuthE",
            "NtNtNtNtBa_4iter6traits8iterator8Iterator24___iterator_get_uncheckedC3app"
        );
        for name in [new, size, get] {
            assert!(runtime_helper(name), "{name}");
            assert!(runtime_helper(&name.replace("14ChunksExactMut", "11ChunksExact")));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("5slice", "5other")));
            assert!(!runtime_helper(&name.replace("MuthE", "MutRhE")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        for bad in [
            new.replace("BW_B1o_", "B1o_BW_"),
            new.replace("BW_B1o_", "BW_BW_"),
            new.replace("7ZipImpl", "7ZipFake"),
            new.replace("3new", "4size"),
            size.replace("NoCoerce", "NoBorrow"),
            size.replace("4size", "3new"),
            get.replace("8Iterator", "8Consumer"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn adapter_helpers_check_the_entire_receiver_chain() {
        let name = concat!(
            "_RNvXs_NtNtNtCs77lLW6x7EPN_4core4iter8adapters6copiedINtB4_6Copied",
            "INtNtB6_6filter6FilterINtNtNtBa_5slice4iter4ItermENCNvCsbnO54ADmzyg_",
            "23rust_iterator_selection15reduce_filtered0EENtNtNtB8_6traits8iterator8Iterator4nextB1T_"
        );
        assert!(runtime_helper(name));
        for bad in [
            name.replace("4core", "4user"),
            name.replace("6copied", "6custom"),
            name.replace("6Copied", "6Custom"),
            name.replace("6filter", "6custom"),
            name.replace("4Iter", "4Walk"),
            name.replace("4next", "4last"),
            name.replace("8iterator", "8consumer"),
            name.replace("B4_", "B6_"),
            name.replace("B4_", "B_"),
            name.replace("B1T_", "B4_"),
            name.replace("Iterm", &format!("Iter{}m", "R".repeat(1024))),
            format!("{name}.llvm"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }
}
