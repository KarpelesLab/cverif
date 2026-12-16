//! An array constant owns its elements. Sharing their allocation across
//! value copies is invisible to Rust code, including indexed writes.
use super::*;

pub(super) enum Place {
    Local(usize),
    Element(usize, usize),
}

impl Place {
    pub(super) fn read(&self, f: &Frame<'_>) -> Eval<Data> {
        let slot = |id: usize| {
            f.locals
                .get(id)
                .and_then(Option::as_ref)
                .or_else(|| f.control?.const_arrays.get(&(id as u32)))
                .ok_or(Invalid)
        };
        match *self {
            Self::Local(id) => slot(id).cloned(),
            Self::Element(id, i) => slot(id)?.element(i),
        }
    }
}

impl Data {
    pub(super) fn element(&self, i: usize) -> Eval<Data> {
        let Self::Array(values) = self else { return Err(Invalid) };
        values.get(i).copied().map(Self::Scalar).ok_or(Invalid)
    }
}

impl EvalContext<'_> {
    pub(super) fn destination(&mut self, f: &mut Frame<'_>, place: &Expr, d: usize) -> Eval<Place> {
        match &place.kind {
            EK::Local(id) => Ok(Place::Local(*id as usize)),
            EK::PtrAdd(array, index, 0) => {
                let EK::Load(base) = &array.kind else {
                    return Err(Invalid);
                };
                let id = local(base)?;
                let i = self.expr(f, index, d)?;
                Ok(Place::Element(id, i as usize))
            }
            _ => Err(Invalid),
        }
    }

    pub(super) fn store(&mut self, f: &mut Frame<'_>, place: Place, value: Data) -> Eval<()> {
        match place {
            Place::Local(id) => *f.locals.get_mut(id).ok_or(Invalid)? = Some(value),
            Place::Element(id, i) => {
                let Some(Data::Array(values)) = f.locals.get_mut(id).ok_or(Invalid)? else {
                    return Err(Invalid);
                };
                if Arc::strong_count(values) > 1 {
                    self.remaining = self.remaining.checked_sub(values.len()).ok_or(Invalid)?;
                }
                *Arc::make_mut(values).get_mut(i).ok_or(Invalid)? = value.scalar()?;
            }
        }
        Ok(())
    }

    pub(super) fn array(&mut self, f: &mut Frame<'_>, place: &Expr, d: usize) -> Eval<Data> {
        let (elem, n) = memory::fixed(self.prog, place.ty).ok_or(Invalid)?;
        if n > memory::MAX_ELEMENTS || !self.prog.is_arith(elem) {
            return Err(Invalid);
        }
        let stride = self.prog.size_of(elem).ok_or(Invalid)?;
        let values = match &place.kind {
            EK::Compound { zero: false, items, .. } if items.len() == n as usize => {
                let mut values = Vec::with_capacity(items.len());
                for (i, (offset, item)) in items.iter().enumerate() {
                    if *offset != i as u32 * stride || item.ty != elem {
                        return Err(Invalid);
                    }
                    values.push(self.expr(f, item, d)?);
                }
                values
            }
            // Only a direct copy of a byte literal. General pointer
            // reads are outside the constant evaluator's memory model.
            EK::Deref(ptr) if elem == UCHAR => {
                let EK::Addr(target) = &ptr.kind else {
                    return Err(Invalid);
                };
                let EK::Str(id) = target.kind else { return Err(Invalid) };
                let bytes = self.prog.strings.get(id as usize).ok_or(Invalid)?;
                if bytes.len() != n as usize {
                    return Err(Invalid);
                }
                self.remaining = self.remaining.checked_sub(bytes.len()).ok_or(Invalid)?;
                bytes.iter().copied().map(u64::from).collect()
            }
            _ => return Err(Invalid),
        };
        Ok(Data::Array(values.into()))
    }
}
