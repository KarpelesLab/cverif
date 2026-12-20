//! Instantiate a const function in its declaring crate. Keep these
//! calls separate from runtime monomorphizations and linker symbols.
use super::*;

// Cargo libraries outlive their input buffers. Retain expanded tokens,
// including the hygienic names of macro-generated parameters and locals.
struct SavedToken {
    text: String,
    line: u32,
    fragment: Option<lex::Fragment>,
    local: Option<Arc<str>>,
}

#[derive(Clone)]
pub(in crate::rust) struct Template {
    pub(super) scope: Scope,
    pub(super) owner: Option<TypeId>,
    pub(super) bindings: Vec<(String, generic::Argument)>,
    module: String,
    loc: Loc,
    c_abi: bool,
    tokens: Arc<[SavedToken]>,
    split: usize,
}

impl Template {
    pub(super) fn new(module: &str, head: Cursor<'_>, body: Cursor<'_>, loc: Loc, c_abi: bool) -> Self {
        let tokens = head
            .t
            .iter()
            .chain(body.t)
            .map(|t| SavedToken {
                text: t.text.into(),
                line: t.line,
                fragment: t.fragment,
                local: t.local.clone(),
            })
            .collect();
        Self {
            scope: Scope::default(),
            owner: None,
            bindings: Vec::new(),
            module: module.into(),
            loc,
            c_abi,
            tokens,
            split: head.t.len(),
        }
    }

    fn tokens(&self) -> Vec<Token<'_>> {
        self.tokens
            .iter()
            .map(|t| Token {
                text: &t.text,
                line: t.line,
                fragment: t.fragment,
                local: t.local.clone(),
            })
            .collect()
    }
}

fn defining_scope(names: &Names, scope: &Scope) -> Result<Names> {
    let mut root = nested(names)?;
    root.block = scope.clone();
    root.current_impl = None;
    root.associated.context = None;
    root.associated.bounds.clear();
    root.associated.receiver_fields.clear();
    // Binding a generic parameter fails if its key was already in use.
    // Removing exactly those keys recovers the module's original items.
    for path in root.generic_bindings.drain(..) {
        root.types.named.remove(&path);
        root.primitive_names.remove(&path);
        root.primitive_params.remove(&path);
        root.const_names.remove(&path);
        root.constants.remove(&path);
    }
    Ok(root)
}

impl<'a> Parser<'_, 'a> {
    pub(in crate::rust) fn const_target(&self, spelling: &str, path: &str) -> Result<Option<Arc<Template>>> {
        if self.generics.is_some() {
            return Ok(None);
        }
        let def = self.names.const_template(path)?;
        if def.as_ref().is_some_and(|d| d.owner.is_some())
            && self
                .names
                .associated_path(self.module, spelling, path.into(), associated::Kind::Value)?
                != path
        {
            return Err("unresolved Rust generic associated function".into());
        }
        Ok(def)
    }

    pub(in crate::rust) fn generic_const_call(
        &mut self,
        loc: Loc,
        path: &str,
        source: &Template,
        c: &mut Cursor<'a>,
        depth: usize,
        want: Option<TypeId>,
    ) -> Result<Expr> {
        let tokens = source.tokens();
        let (head, body) = tokens.split_at(source.split);
        let abi = if source.c_abi { Abi::C } else { Abi::Native };
        let def = generic::Template::parse(
            &source.module,
            Cursor::new(head, source.loc.file),
            Cursor::new(body, source.loc.file),
            source.loc,
            abi,
        )?;
        let (args, values) = self.generic_arguments(&def, c, depth, want.map(generic::Expected::plain))?;
        if args
            .iter()
            .any(|arg| !self.prog.is_arith(arg.ty) || arg.value.is_some() && self.prog.is_float(arg.ty))
        {
            return Err("non-scalar generic Rust const argument".into());
        }
        let dependency = self.names.dependency_item(path)?;
        let (root, item) = match &dependency {
            Some((lib, item)) => (&lib.names, item.as_str()),
            None => (&*self.names, path),
        };
        let suffix = args
            .iter()
            .map(|a| format!("{}:{}", a.ty, a.text))
            .collect::<Vec<_>>()
            .join(",");
        let key = format!("<const instance {item}>::<{suffix}>");
        let mut call = Call {
            path: key.clone(),
            dependency: None,
        };
        // The regular two-pass resolver publishes the concrete signature
        // before reading the body, so recursion reuses this specialization.
        let ft = if let Some(f) = root.const_functions.get(&key) {
            f.ty.clone()
        } else {
            let mut base = defining_scope(root, &source.scope)?;
            // The impl and function introduce separate lists of parameters.
            // A concrete owner determines the former before call inference.
            if !source.bindings.is_empty() {
                base = generic::bind(
                    &base,
                    &source.module,
                    source.bindings.iter().map(|(name, arg)| (name.as_str(), arg)),
                )?;
            }
            let mut scoped = def.bind_const(&base, &args)?;
            scoped.current_impl = source.owner;
            let mut functions = Functions::default();
            functions.signatures.push(Source {
                module: def.module,
                owner: None,
                bindings: Vec::new(),
                path: key.clone(),
                head: def.signature,
                body: def.body,
                loc: source.loc,
                c_abi: source.c_abi,
            });
            functions.resolve(self.prog, &mut scoped);
            if functions.len() != 0 {
                return Err(format!("unresolved generic Rust const fn '{item}'"));
            }
            let ft = scoped.const_functions[&key].ty.clone();
            if dependency.is_some() {
                call.dependency = Some(Box::new(scoped));
            } else {
                self.names.to_mut().const_functions = scoped.const_functions;
            }
            ft
        };
        if values.len() != ft.params.len() {
            return Err("generic const fn argument count mismatch".into());
        }
        let values = values
            .into_iter()
            .zip(&ft.params)
            .map(|(v, &ty)| self.resolve(v, ty))
            .collect::<Result<Vec<_>>>()?;
        Ok(self.const_invocation(loc, call, ft, values))
    }
}
