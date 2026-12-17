//! The macros of AtomECS: `#[per_atom]`, `#[gpu_component]`, and the derives `Lerp` and `Clearable`. Use them through
//! `atomecs`, which explains how, and re-exports each derive next to its trait.
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{format_ident, quote, ToTokens};
use syn::{
    parse::{Parse, ParseStream, Parser},
    parse_macro_input, parse_quote,
    spanned::Spanned,
    Data, DeriveInput, Error, Expr, Fields, FnArg, GenericArgument, GenericParam, Ident, ItemFn,
    ItemStruct, LitInt, Member, Pat, PathArguments, Result, Token, Type,
};

/// Turns a function of one atom into a system that runs it for every atom. See `atomecs::per_atom`.
#[proc_macro_attribute]
pub fn per_atom(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemFn);
    system(args.into(), item)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

/// Lets GPU kernels read a struct. It stays as written on the CPU, in SI units and `f64`. See `atomecs::gpu`.
///
/// Fields can say `#[gpu(unit = METRE / SECOND)]`, the SI unit of the field, and `#[gpu(fixed = 6)]`, to store a vector
/// that is added to on every step in fixed point, with 6 bits less for the whole number.
///
/// A component gets `on_insert` and `on_remove` hooks, which tell the GPU backend when atoms gain or lose it, so it
/// cannot have hooks of its own for these.
///
/// `#[gpu_component(flag)]` makes a flag: a struct of one `bool`, which kernels only ever raise (set to `true`). It
/// implements `atomecs::gpu_data::Flag`. The GPU backend reads a flag back by listing the atoms whose flag is raised,
/// rather than copying the value of every atom.
#[proc_macro_attribute]
pub fn gpu_component(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemStruct);
    let is_flag = match args.to_string().as_str() {
        "" => false,
        "flag" => true,
        _ => {
            let args: Tokens = args.into();
            return Error::new(args.span(), "expected no arguments, or `flag`")
                .to_compile_error()
                .into();
        }
    };
    component(item, is_flag)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

fn is(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == name))
}

fn component(mut item: ItemStruct, is_flag: bool) -> Result<Tokens> {
    let kernel = quote!(::atomecs::per_atom::__kernel);
    let host = quote!(::atomecs::gpu_data);
    let name = item.ident.clone();
    let (mut put, mut get, mut size) = (vec![], vec![], vec![]);
    // The struct in kernels: only documentation is kept of its attributes.
    let mut gpu = item.clone();
    gpu.attrs.retain(|a| a.path().is_ident("doc"));
    // Derives which kernels use too. Others, such as `Component`, are only for the CPU.
    let mut kept = vec![];
    for attr in item.attrs.iter().filter(|a| a.path().is_ident("derive")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("Default") || meta.path.is_ident("Clearable") {
                kept.push(meta.path);
            }
            Ok(())
        })?;
    }
    if !kept.is_empty() {
        gpu.attrs.push(parse_quote!(#[derive(#(#kept),*)]));
    }
    // Components tell the GPU backend when atoms gain or lose them, through hooks, which cost less than observers.
    // Resources are left alone.
    let mut is_component = false;
    for attr in item.attrs.iter().filter(|a| a.path().is_ident("derive")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("Component") {
                is_component = true;
            }
            Ok(())
        })?;
    }
    for attr in item.attrs.iter().filter(|a| a.path().is_ident("component")) {
        let tokens = attr.meta.to_token_stream().to_string();
        if tokens.contains("on_insert") || tokens.contains("on_remove") {
            return Err(Error::new(
                attr.span(),
                "`#[gpu_component]` adds its own `on_insert` and `on_remove` hooks",
            ));
        }
    }
    if is_component {
        item.attrs.push(parse_quote!(#[component(
            on_insert = ::atomecs::record::hook_insert::<Self>,
            on_remove = ::atomecs::record::hook_remove::<Self>
        )]));
    }
    let mut has_bool = false;
    for (i, (field, gpu_field)) in item
        .fields
        .iter_mut()
        .zip(gpu.fields.iter_mut())
        .enumerate()
    {
        let (mut unit, mut fixed) = (quote!(1.0), None::<LitInt>);
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("gpu")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("unit") {
                    let e: Expr = meta.value()?.parse()?;
                    unit = quote!(#e);
                } else if meta.path.is_ident("fixed") {
                    fixed = Some(meta.value()?.parse()?);
                } else {
                    return Err(meta.error("expected `unit = ...` or `fixed = ...`"));
                }
                Ok(())
            })?;
        }
        field.attrs.retain(|a| !a.path().is_ident("gpu"));
        gpu_field.attrs.retain(|a| a.path().is_ident("doc"));
        has_bool |= is(&field.ty, "bool");
        let ty = &field.ty;
        let member = field
            .ident
            .clone()
            .map(Member::Named)
            .unwrap_or(Member::Unnamed(i.into()));
        let bits = match &fixed {
            Some(b) => quote!(Some(#b)),
            None => quote!(None),
        };
        let unit = quote!({
            #[allow(unused_imports)]
            use ::atomecs::real::gpu_unit::*;
            #unit
        });
        put.push(quote!(<#ty as #host::Leaf>::put(&self.#member, #unit, #bits, out);));
        get.push(quote!(#member: <#ty as #host::Leaf>::get(from, #unit, #bits)));
        size.push(quote!(<#ty as #host::Leaf>::size(#bits)));
        if let Some(b) = fixed {
            gpu_field.ty = parse_quote!(::atomecs::real::Fixed3<#b>);
        }
    }

    // Kernels cannot hold empty types such as `PhantomData`. `Rate<T>` only differs from `Rate<U>` so that Bevy can
    // tell them apart, so in kernels both are names for one struct without the type parameters.
    let mut alias = quote!();
    let mut gpu_name = name.clone();
    if gpu.fields.iter().any(|f| is(&f.ty, "PhantomData")) {
        let Fields::Named(fields) = &mut gpu.fields else {
            return Err(Error::new(
                name.span(),
                "use named fields with `PhantomData`",
            ));
        };
        fields.named = std::mem::take(&mut fields.named)
            .into_iter()
            .filter(|f| !is(&f.ty, "PhantomData"))
            .collect();
        let vis = gpu.vis.clone();
        let types: Vec<_> = gpu
            .generics
            .type_params()
            .map(|t| t.ident.clone())
            .collect();
        gpu_name = format_ident!("{name}Fields");
        gpu.ident = gpu_name.clone();
        gpu.generics = Default::default();
        alias = quote! {
            #[cfg(target_arch = "spirv")]
            #vis type #name<#(#types),*> = <(#(#types,)*) as #kernel::Always<#gpu_name>>::Is;
        };
    }

    // Nor can they store `bool`, so such a struct is stored with `u32` instead.
    let stored = if has_bool {
        let stored_name = format_ident!("{name}Stored");
        let (mut fields, mut pack, mut unpack) = (vec![], vec![], vec![]);
        for (i, f) in gpu.fields.iter().enumerate() {
            let member = f
                .ident
                .clone()
                .map(Member::Named)
                .unwrap_or(Member::Unnamed(i.into()));
            let at = format_ident!("f{i}");
            if is(&f.ty, "bool") {
                fields.push(quote!(#at: u32));
                pack.push(quote!(#at: self.#member as u32));
                unpack.push(quote!(#member: s.#at != 0));
            } else {
                let ty = &f.ty;
                fields.push(quote!(#at: #ty));
                pack.push(quote!(#at: self.#member));
                unpack.push(quote!(#member: s.#at));
            }
        }
        quote! {
            #[cfg(target_arch = "spirv")]
            #[doc(hidden)]
            #[repr(C)]
            #[derive(Clone, Copy)]
            pub struct #stored_name { #(#fields),* }
            #[cfg(target_arch = "spirv")]
            impl #kernel::Stored for #gpu_name {
                type As = #stored_name;
                #[inline]
                fn unpack(s: &Self::As) -> Self {
                    #gpu_name { #(#unpack),* }
                }
            }
            #[cfg(target_arch = "spirv")]
            impl #kernel::Pack for #gpu_name {
                #[inline]
                fn pack(&self) -> Self::As {
                    #stored_name { #(#pack),* }
                }
            }
        }
    } else {
        quote! {
            #[cfg(target_arch = "spirv")]
            impl #kernel::Stored for #gpu_name {
                type As = Self;
                #[inline]
                fn unpack(s: &Self) -> Self {
                    *s
                }
            }
            #[cfg(target_arch = "spirv")]
            impl #kernel::Pack for #gpu_name {
                #[inline]
                fn pack(&self) -> Self {
                    *self
                }
            }
        }
    };
    let (impl_generics, type_generics, where_clause) = item.generics.split_for_impl();
    // A flag is raised by setting its one `bool`.
    let (raise, flag) = match is_flag {
        false => (quote!(), quote!()),
        true => {
            let fields: Vec<_> = item.fields.iter().collect();
            let [field] = fields.as_slice() else {
                return Err(Error::new(name.span(), "a flag has one field, a `bool`"));
            };
            if !is(&field.ty, "bool") || !item.generics.params.is_empty() {
                return Err(Error::new(name.span(), "a flag has one field, a `bool`"));
            }
            let member = field
                .ident
                .clone()
                .map(Member::Named)
                .unwrap_or(Member::Unnamed(0.into()));
            (
                quote!(const RAISE: ::core::option::Option<fn(&mut Self)> = Some(|flag| flag.#member = true);),
                quote! {
                    #[cfg(not(target_arch = "spirv"))]
                    impl #host::Flag for #name {
                        fn is_raised(&self) -> bool {
                            self.#member
                        }
                    }
                },
            )
        }
    };
    Ok(quote! {
        #flag
        #[cfg(not(target_arch = "spirv"))]
        #item
        #[cfg(target_arch = "spirv")]
        #[repr(C)]
        #[derive(Clone, Copy)]
        #gpu
        #alias
        #stored
        #[cfg(not(target_arch = "spirv"))]
        impl #impl_generics #host::GpuData for #name #type_generics #where_clause {
            fn size() -> usize {
                0 #(+ #size)*
            }
            fn put(&self, out: &mut ::std::vec::Vec<u8>) {
                #(#put)*
            }
            fn get(from: &mut &[u8]) -> Self {
                #name { #(#get),* }
            }
            const HAS_GPU_HOOKS: bool = #is_component;
            #raise
        }
    })
}

/// What an argument of the function belongs to.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Atom,
    Other,
    Linked,
    Resource,
    Random,
    /// All grids of one type, as `&Field<T>`
    Field,
}

struct Arg {
    role: Role,
    name: Ident,
    /// The type behind the reference, `Res` or `Option`.
    ty: Type,
    write: bool,
    optional: bool,
}

/// Whether `tokens` contain the identifier `name`.
fn mentions(tokens: Tokens, name: &Ident) -> bool {
    tokens.into_iter().any(|t| match t {
        proc_macro2::TokenTree::Ident(i) => i == *name,
        proc_macro2::TokenTree::Group(g) => mentions(g.stream(), name),
        _ => false,
    })
}

/// The type parameters that make a difference to the function, rather than only choosing entities, such as
/// `FilterT` in `filter = With<FilterT>`. Only these have their own GPU kernels.
fn relevant(item: &ItemFn) -> Vec<Ident> {
    let used: Tokens = {
        let (inputs, block) = (&item.sig.inputs, &item.block);
        quote!(#inputs #block)
    };
    item.sig
        .generics
        .type_params()
        .map(|t| t.ident.clone())
        .filter(|t| mentions(used.clone(), t))
        .collect()
}

/// If `ty` is `Name<T>`, returns `T`.
fn inside<'a>(ty: &'a Type, name: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else { return None };
    let last = path.path.segments.last()?;
    match &last.arguments {
        PathArguments::AngleBracketed(g) if last.ident == name => match g.args.first()? {
            GenericArgument::Type(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// Reads one argument, and changes it to what the function over one atom takes.
fn argument(arg: &mut FnArg) -> Result<Arg> {
    let FnArg::Typed(arg) = arg else {
        return Err(Error::new(arg.span(), "`self` is not allowed"));
    };
    let Pat::Ident(pat) = &*arg.pat else {
        return Err(Error::new(arg.pat.span(), "expected a name"));
    };
    let name = pat.ident.clone();

    let mut role = Role::Atom;
    for attr in &arg.attrs {
        role = match attr.path().get_ident().map(|i| i.to_string()).as_deref() {
            Some("other") if role == Role::Atom => Role::Other,
            Some("linked") if role == Role::Atom => Role::Linked,
            _ => {
                return Err(Error::new(
                    attr.span(),
                    "expected either `#[other]` or `#[linked]`",
                ))
            }
        }
    }
    arg.attrs.clear();

    if let Some(ty) = inside(&arg.ty, "Res").cloned() {
        if role != Role::Atom {
            return Err(Error::new(
                arg.ty.span(),
                "a resource belongs to neither the atom nor the other entity",
            ));
        }
        *arg.ty = parse_quote!(&#ty);
        return Ok(Arg {
            role: Role::Resource,
            name,
            ty,
            write: false,
            optional: false,
        });
    }

    let field = match &*arg.ty {
        Type::Reference(r) if r.mutability.is_none() => inside(&r.elem, "Field").cloned(),
        _ => None,
    };
    if let Some(ty) = field {
        if role != Role::Atom {
            return Err(Error::new(
                arg.ty.span(),
                "a field belongs to neither the atom nor the other entity",
            ));
        }
        return Ok(Arg {
            role: Role::Field,
            name,
            ty,
            write: false,
            optional: false,
        });
    }

    if let Some(ty) = inside(&arg.ty, "Option").cloned() {
        if role != Role::Other {
            return Err(Error::new(
                arg.ty.span(),
                "only `#[other]` arguments can be optional. Use `filter` to choose atoms",
            ));
        }
        // GPUs have no null pointers, so there is no `Option<&T>` in kernels.
        if matches!(ty, Type::Reference(_)) {
            return Err(Error::new(
                arg.ty.span(),
                "take an optional `#[other]` argument by value, as `Option<T>`, as GPU kernels cannot hold `Option<&T>`",
            ));
        }
        return Ok(Arg {
            role,
            name,
            ty,
            write: false,
            optional: true,
        });
    }
    let Type::Reference(reference) = &*arg.ty else {
        return Err(Error::new(
            arg.ty.span(),
            "expected `&Component`, `&mut Component`, `Res<Resource>`, `&Field<Grid>` or `&mut Random`",
        ));
    };
    let (ty, write) = ((*reference.elem).clone(), reference.mutability.is_some());
    if matches!(&ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Random")) {
        if role != Role::Atom || !write {
            return Err(Error::new(
                arg.ty.span(),
                "expected `&mut Random`, without attributes",
            ));
        }
        role = Role::Random;
    }
    if role == Role::Other && write {
        return Err(Error::new(
            arg.ty.span(),
            "every atom would write to the same `#[other]` entity at once. \
             Write to the atom, or to a `#[linked]` value",
        ));
    }
    Ok(Arg {
        role,
        name,
        ty,
        write,
        optional: false,
    })
}

fn system(attributes: Tokens, mut item: ItemFn) -> Result<Tokens> {
    let (mut filter, mut other_filter): (Type, Type) = (parse_quote!(()), parse_quote!(()));
    let mut filters_others = None;
    let mut clear = None;
    syn::meta::parser(|meta| {
        if meta.path.is_ident("clear") {
            clear = Some(meta.path.span());
        } else if meta.path.is_ident("filter") {
            filter = meta.value()?.parse()?;
        } else if meta.path.is_ident("other_filter") {
            filters_others = Some(meta.path.span());
            other_filter = meta.value()?.parse()?;
        } else {
            return Err(meta.error("expected `filter = ...`, `other_filter = ...` or `clear`"));
        }
        Ok(())
    })
    .parse2(attributes)?;

    let args = item
        .sig
        .inputs
        .iter_mut()
        .map(argument)
        .collect::<Result<Vec<_>>>()?;
    let with = |role: Role| args.iter().filter(move |a| a.role == role);
    let linked = with(Role::Linked).next();
    let looped = linked.is_some() || with(Role::Other).next().is_some();
    let random = with(Role::Random).next().is_some();
    if let (false, Some(span)) = (looped, filters_others) {
        return Err(Error::new(
            span,
            "this function has no `#[other]` or `#[linked]` arguments",
        ));
    }
    // `clear` is for `atomecs::clear::clear_values`: the GPU backend relies on it to set its one argument without
    // looking at what was there before.
    if let Some(span) = clear {
        if args.len() != 1 || args[0].role != Role::Atom || !args[0].write {
            return Err(Error::new(
                span,
                "`clear` needs exactly one argument, `&mut` a component of the atom",
            ));
        }
    }
    let clears = clear.is_some();

    // Everything the generated system refers to
    let lib = quote!(::atomecs::per_atom::__macro);
    // Names that cannot clash with those of the function's arguments
    let hidden = |name: &str| Ident::new(&format!("__{name}"), Span::mixed_site());
    let [atoms, others, batches, source, number, index, stream] = [
        "atoms", "others", "batches", "source", "number", "index", "stream",
    ]
    .map(hidden);

    // The function over one atom goes inside the system, under another name.
    let name = item.sig.ident.clone();
    let vis = std::mem::replace(&mut item.vis, syn::Visibility::Inherited);
    let attrs = std::mem::take(&mut item.attrs);
    let physics = format_ident!("__{name}");
    item.sig.ident = physics.clone();

    let generics = item.sig.generics.clone();
    let params = &generics.params;
    let predicates = generics.where_clause.iter().flat_map(|w| &w.predicates);
    let types: Vec<_> = generics.type_params().map(|t| &t.ident).collect();
    let generic_args: Vec<_> = params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(t) => Some(&t.ident),
            GenericParam::Const(c) => Some(&c.ident),
            GenericParam::Lifetime(_) => None,
        })
        .collect();
    let n = linked.map(|_| quote!(const N: usize,));

    // ---- Parameters of the system ----
    let mut items = vec![];
    let mut names = vec![];
    if random {
        items.push(quote!(&'static #lib::AtomNumber));
        names.push(quote!(#number));
    }
    for a in args
        .iter()
        .filter(|a| matches!(a.role, Role::Atom | Role::Linked))
    {
        let (name, ty, mutable) = (&a.name, &a.ty, a.write.then(|| quote!(mut)));
        let ty = match a.role {
            Role::Linked => quote!(#lib::Linked<#ty, N>),
            _ => quote!(#ty),
        };
        items.push(quote!(&'static #mutable #ty));
        names.push(quote!(#mutable #name));
    }
    let mut other_items = vec![];
    let mut other_names = vec![];
    if let Some(a) = linked {
        let ty = &a.ty;
        other_items.push(quote!(&'static <#ty as #lib::PerOther>::Index));
        other_names.push(quote!(#index));
    }
    for a in with(Role::Other) {
        let (name, ty) = (&a.name, &a.ty);
        other_items.push(match a.optional {
            true => quote!(::core::option::Option<&'static #ty>),
            false => quote!(&'static #ty),
        });
        other_names.push(quote!(#name));
    }
    let others_param = looped.then(|| {
        quote! {
            #others: #lib::Query<(#(#other_items,)*), (#lib::Without<#lib::Atom>, #other_filter)>,
        }
    });
    let source_param = random.then(|| quote!(#source: #lib::RandomSource,));
    let gpu = hidden("gpu");
    let gpu_param = quote!(#gpu: ::core::option::Option<#lib::Res<#lib::GpuQueue>>,);
    // So that the GPU backend can find clears in a schedule
    let clear_param = clears.then(|| {
        let marker = hidden("clears");
        quote!(#marker: ::core::option::Option<#lib::Res<#lib::Clears>>,)
    });
    let resources = with(Role::Resource).map(|a| {
        let (name, ty) = (&a.name, &a.ty);
        quote!(#name: #lib::Res<#ty>,)
    });
    let grids = |a: &Arg| hidden(&format!("{}_grids", a.name));
    let version = |a: &Arg| hidden(&format!("{}_version", a.name));
    let field_params = with(Role::Field).map(|a| {
        let (name, ty) = (&a.name, &a.ty);
        quote! {
            #name: #lib::Query<
                (#lib::Entity, #lib::Ref<'static, <#ty as #lib::Grid>::Component>),
                #lib::Without<#lib::Atom>,
            >,
        }
    });
    // The grids of each field, gathered once rather than for every atom
    let fields = with(Role::Field).map(|a| {
        let (name, ty, grids, version) = (&a.name, &a.ty, grids(a), version(a));
        quote! {
            let #grids: ::std::vec::Vec<&<#ty as #lib::Grid>::Component> =
                #name.iter().map(|(_, g)| g.into_inner()).collect();
            let #version = #lib::field_version(#name.iter().map(|(e, g)| (e, g.last_changed())));
            let #name = #lib::Field::new(&#grids);
        }
    });

    // ---- Body ----
    let call = args.iter().map(|a| {
        let name = &a.name;
        match (a.role, a.write) {
            (Role::Atom, true) => quote!(&mut *#name),
            (Role::Atom | Role::Other, _) => quote!(#name),
            (Role::Field, _) => quote!(&#name),
            (Role::Resource, _) => quote!(&*#name),
            (Role::Linked, true) => quote!(&mut #name.contents[#index]),
            (Role::Linked, false) => quote!(&#name.contents[#index]),
            // Every laser needs its own random numbers.
            (Role::Random, _) if linked.is_some() => {
                quote!(&mut #source.get(#stream, #number, #index as u32 + 1))
            }
            (Role::Random, _) => quote!(&mut #source.get(#stream, #number, 0)),
        }
    });
    if random && looped && linked.is_none() {
        return Err(Error::new(
            with(Role::Random).next().unwrap().name.span(),
            "random numbers need a `#[linked]` argument here, to differ between `#[other]` entities",
        ));
    }
    let call = quote!(#physics::<#(#generic_args),*>(#(#call),*););
    let gather = looped.then(|| {
        // Optional values are copied, as the function takes them by value.
        let values = with(Role::Other).map(|a| {
            let name = &a.name;
            match a.optional {
                true => quote!(#name.copied()),
                false => quote!(#name),
            }
        });
        let item = match linked {
            Some(_) => quote!((#lib::index_below::<_, N>(#index), #(#values,)*)),
            None => quote!((#(#values,)*)),
        };
        // Going through the query for every atom would be slow.
        quote! {
            let #others: ::std::vec::Vec<_> = #others.iter().map(|(#(#other_names,)*)| #item).collect();
            if #others.is_empty() {
                return;
            }
        }
    });
    let call = match looped {
        true => {
            let other_args = with(Role::Other).map(|a| &a.name);
            let first = linked.map(|_| quote!(#index,));
            quote!(for &(#first #(#other_args,)*) in &#others { #call })
        }
        false => call,
    };
    let stream_of = random.then(|| {
        let name = name.to_string();
        quote! {
            let #stream = #lib::stream(
                concat!(module_path!(), "::", #name),
                &[#(::core::any::type_name::<#types>()),*],
            );
        }
    });
    // ---- What the GPU backend is told instead ----
    let position = |a: &Arg| {
        let i =
            with(Role::Other).position(|o| o.name == a.name).unwrap() + linked.is_some() as usize;
        syn::Index::from(i)
    };
    let describe = args.iter().map(|a| {
        let (name, ty, write) = (&a.name, &a.ty, a.write);
        match a.role {
            Role::Atom => quote!(#lib::Arg::atom::<#ty>(#write)),
            Role::Linked => quote!(#lib::Arg::linked::<#ty, N>(#write)),
            Role::Resource => quote!(#lib::Arg::resource::<#ty>(&*#name)),
            Role::Field => {
                let (grids, version) = (grids(a), version(a));
                quote!(#lib::Arg::field::<#ty>(#gpu, #version, &#grids))
            }
            Role::Random => quote!(#lib::Arg::random(#source.seed(), #source.step(), #source.rounds())),
            Role::Other => {
                let at = position(a);
                match a.optional {
                    true => quote!(#lib::Arg::other::<::core::option::Option<#ty>>(#others.iter().map(|o| &o.#at))),
                    false => quote!(#lib::Arg::other::<#ty>(#others.iter().map(|o| o.#at))),
                }
            }
        }
    });
    let over = match (linked, with(Role::Other).next()) {
        (Some(l), _) => {
            let ty = &l.ty;
            quote!(::core::option::Option::Some(#lib::Over {
                group: ::core::any::TypeId::of::<<#ty as #lib::PerOther>::Index>(),
                positions: #others.iter().map(|o| o.0).collect(),
                limit: ::core::option::Option::Some(N),
            }))
        }
        (None, Some(o)) => {
            let ty = &o.ty;
            quote!(::core::option::Option::Some(#lib::Over {
                group: ::core::any::TypeId::of::<#ty>(),
                positions: (0..#others.len()).collect(),
                limit: ::core::option::Option::None,
            }))
        }
        (None, None) => quote!(::core::option::Option::None),
    };
    let relevant = relevant(&item);
    let name_text = name.to_string();
    // Which kernel: see `kernel`
    let kinds = item.sig.generics.params.iter().filter_map(|p| match p {
        GenericParam::Type(t) if relevant.contains(&t.ident) => {
            let t = &t.ident;
            Some(quote!(#lib::short_name::<#t>()))
        }
        GenericParam::Const(c) => {
            let c = &c.ident;
            Some(quote!(::std::format!("_{}", #c)))
        }
        _ => None,
    });
    let stream_value = match random {
        true => quote!(#stream),
        false => quote!(0),
    };
    let record = quote! {
        if let ::core::option::Option::Some(#gpu) = &#gpu {
            #gpu.record(#lib::Stage {
                name: #name_text,
                types: ::std::vec![#(#kinds),*],
                args: ::std::vec![#(#describe),*],
                filter: <#filter as #lib::AtomFilter>::condition(),
                over: #over,
                stream: #stream_value,
                clear: #clears,
                watch: {
                    let mut watch = ::std::vec::Vec::new();
                    <#filter as #lib::AtomFilter>::watch(&mut watch);
                    watch
                },
            });
            return;
        }
    };
    let gpu_bounds = args.iter().filter(|a| a.role != Role::Random).map(|a| {
        let ty = &a.ty;
        match a.role {
            Role::Field => quote!(#ty: #lib::Grid,),
            _ => quote!(#ty: #lib::GpuData,),
        }
    });
    // So that an argument's type can be a type parameter, as in `clear_values<T>(value: &mut T)`. The GPU backend
    // needs every component of an atom to be mutable, to copy values back.
    let component_bounds = with(Role::Atom).map(|a| {
        let ty = &a.ty;
        quote!(#ty: #lib::Component<Mutability = #lib::Mutable>,)
    });

    // Mark each component as changed once, rather than for every laser.
    let writes = args
        .iter()
        .filter(|a| a.write && matches!(a.role, Role::Atom | Role::Linked))
        .map(|a| &a.name);

    let kernel = kernel(&name, &item, &args, &generics, &relevant)?;

    Ok(quote! {
        #(#attrs)*
        #[cfg(not(target_arch = "spirv"))]
        #[allow(clippy::too_many_arguments, clippy::type_complexity)]
        #vis fn #name<#n #params>(
            mut #atoms: #lib::Query<(#(#items,)*), (#lib::With<#lib::Atom>, #filter)>,
            #others_param
            #(#resources)*
            #(#field_params)*
            #source_param
            #gpu_param
            #clear_param
            #batches: #lib::Res<#lib::AtomECSBatchStrategy>,
        )
        where
            // `Added` and `Changed` are not allowed.
            #filter: #lib::AtomFilter,
            #other_filter: #lib::ArchetypeFilter,
            // Every argument can be sent to the GPU.
            #(#gpu_bounds)*
            #(#component_bounds)*
            #(#predicates,)*
        {
            #[inline]
            #[allow(clippy::too_many_arguments)]
            #item

            #gather
            #(#fields)*
            #stream_of
            #record
            #atoms
                .par_iter_mut()
                .batching_strategy(#batches.0.clone())
                .for_each(|(#(#names,)*)| {
                    #(let #writes = &mut *#writes;)*
                    #call
                });
        }

        #kernel
    })
}

/// For GPU kernels: the function over one atom, and a macro that makes a kernel of it.
///
/// `name_kernel!(Type1, Type2, 100)` makes the kernel `name::Type1::Type2::_100::kernel`, for the given generic
/// parameters, in order. Types must be in scope, and constants integers. A generic type such as `Total<Rb87>` makes
/// the module `Total_Rb87`; see [type_module]. Type parameters which only choose
/// entities are left out. Each argument is its own
/// buffer, holding one value. The GPU backend joins kernels into one, and points each argument at the right
/// value for the atom; see `atomecs::gpu`.
fn kernel(
    name: &Ident,
    item: &ItemFn,
    args: &[Arg],
    generics: &syn::Generics,
    relevant: &[Ident],
) -> Result<Tokens> {
    let lib = quote!(::atomecs::per_atom::__kernel);
    let mut item = item.clone();
    item.vis = parse_quote!(pub);
    let physics = &item.sig.ident;

    let dollar = proc_macro2::Punct::new('$', proc_macro2::Spacing::Alone);
    let mut params = vec![];
    let mut defines = vec![];
    let mut generic_args = vec![];
    // Each type that makes a difference has a module of its own name, so that the GPU backend can find the kernel.
    let mut modules = vec![];
    let depth = generics
        .params
        .iter()
        .filter(|p| match p {
            GenericParam::Type(t) => relevant.contains(&t.ident),
            GenericParam::Const(_) => true,
            GenericParam::Lifetime(_) => false,
        })
        .count();
    for p in &generics.params {
        match p {
            GenericParam::Type(t) if relevant.contains(&t.ident) => {
                let t = &t.ident;
                params.push(quote!(#dollar #t:ty));
                let depth = LitInt::new(&(depth + 1).to_string(), Span::call_site());
                defines.push(quote!(
                    ::atomecs::per_atom::__kernel::alias! { #t; #depth; #dollar #t }
                ));
                modules.push(quote!(#dollar #t));
                generic_args.push(t);
            }
            // Only chooses entities, which the CPU does.
            GenericParam::Type(t) => {
                let t = &t.ident;
                defines.push(quote!(type #t = ();));
                generic_args.push(t);
            }
            GenericParam::Const(c) => {
                let (n, ty) = (&c.ident, &c.ty);
                params.push(quote!(#dollar #n:literal));
                defines.push(quote!(const #n: #ty = #dollar #n;));
                modules.push(quote!(#dollar #n));
                generic_args.push(n);
            }
            GenericParam::Lifetime(_) => {}
        }
    }

    let mut inputs = vec![];
    let mut load = vec![];
    let mut pass = vec![];
    let mut store = vec![];
    for (i, a) in args.iter().enumerate() {
        let (n, ty) = (&a.name, &a.ty);
        let binding = LitInt::new(&i.to_string(), Span::call_site());
        let value = format_ident!("__value_{n}");
        // A field is one buffer, holding every grid.
        if a.role == Role::Field {
            inputs.push(quote! {
                #[spirv(storage_buffer, descriptor_set = 0, binding = #binding)] #n: &#lib::spirv_std::RuntimeArray<u32>
            });
            load.push(quote!(let #value = #lib::Field::<#ty>::new(#n);));
            pass.push(quote!(&#value));
            continue;
        }
        let stored = match a.optional {
            true => quote!(::core::option::Option<#ty>),
            false => quote!(#ty),
        };
        let written = a.write && a.role != Role::Random;
        let m = written.then(|| quote!(mut));
        inputs.push(quote! {
            #[spirv(storage_buffer, descriptor_set = 0, binding = #binding)] #n: &#m <#stored as #lib::Stored>::As
        });
        let m = a.write.then(|| quote!(mut));
        load.push(quote!(let #m #value = <#stored as #lib::Stored>::unpack(#n);));
        pass.push(match (a.write, a.optional) {
            (true, _) => quote!(&mut #value),
            (false, true) => quote!(#value),
            (false, false) => quote!(&#value),
        });
        if written {
            store.push(quote!(*#n = #lib::Pack::pack(&#value);));
        }
    }
    let make = format_ident!("{name}_kernel");
    let kernel = quote! {
        use #lib::spirv_std::{self, spirv};
        #(#defines)*
        #[spirv(compute(threads(1)))]
        pub fn kernel(#(#inputs),*) {
            #(#load)*
            #physics::<#(#generic_args),*>(#(#pass),*);
            #(#store)*
        }
    };
    // `name::Type1::Type2::kernel`
    let kernel = modules.iter().rev().fold(kernel, |inner, m| {
        quote! {
            ::atomecs::per_atom::__kernel::module! { #m; #inner }
        }
    });
    Ok(quote! {
        #[cfg(target_arch = "spirv")]
        #[doc(hidden)]
        #[inline]
        #[allow(clippy::too_many_arguments)]
        #item

        #[cfg(target_arch = "spirv")]
        #[doc(hidden)]
        #[macro_export]
        macro_rules! #make {
            (#(#params),*) => {
                #[allow(unused_imports, non_camel_case_types, non_upper_case_globals)]
                pub mod #name {
                    use super::*;
                    #kernel
                }
            };
        }
    })
}

/// The module of a kernel for a type: its name, and for a generic type the names of its arguments after it, as in
/// `Total_Rb87` for `Total<Rb87>`. Must agree with `short_name` in `atomecs::record`.
fn type_module(ty: &Type) -> Result<Ident> {
    fn name(ty: &Type, out: &mut String) -> Result<()> {
        match ty {
            Type::Group(g) => name(&g.elem, out),
            Type::Paren(p) => name(&p.elem, out),
            Type::Path(p) if p.qself.is_none() => {
                let last = p.path.segments.last().unwrap();
                out.push_str(&last.ident.to_string());
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    for a in &args.args {
                        match a {
                            GenericArgument::Type(t) => {
                                out.push('_');
                                name(t, out)?;
                            }
                            GenericArgument::Const(Expr::Lit(l)) => {
                                out.push('_');
                                out.push_str(&quote!(#l).to_string());
                            }
                            _ => return Err(Error::new(a.span(), "expected a type or an integer")),
                        }
                    }
                }
                Ok(())
            }
            _ => Err(Error::new(ty.span(), "expected the name of a type")),
        }
    }
    let mut out = String::new();
    name(ty, &mut out)?;
    Ok(Ident::new(&out, ty.span()))
}

/// The type itself if it is a single name, else `None`.
fn single_name(ty: &Type) -> Option<&Ident> {
    match ty {
        Type::Group(g) => single_name(&g.elem),
        Type::Path(p) if p.qself.is_none() => p.path.get_ident(),
        _ => None,
    }
}

/// `alias! { T; 3; Type }` is `type T = Type;` inside the modules of a kernel. A type that is a single name is also the
/// name of one of those modules, so is found 3 modules up, where the kernel macro was used. Used by kernels.
#[doc(hidden)]
#[proc_macro]
pub fn alias(input: TokenStream) -> TokenStream {
    struct Alias(Ident, usize, Type);
    impl Parse for Alias {
        fn parse(input: ParseStream) -> Result<Self> {
            let name = input.parse()?;
            input.parse::<Token![;]>()?;
            let depth = input.parse::<LitInt>()?.base10_parse()?;
            input.parse::<Token![;]>()?;
            Ok(Alias(name, depth, input.parse()?))
        }
    }
    let Alias(name, depth, ty) = parse_macro_input!(input as Alias);
    match single_name(&ty) {
        Some(single) => {
            let up = std::iter::repeat_n(quote!(super::), depth);
            quote!(type #name = #(#up)* #single;)
        }
        None => quote!(type #name = #ty;),
    }
    .into()
}

/// `module! { Name; items }` is `pub mod Name { use super::*; items }`, and `module! { 100; items }` is the same with the
/// module called `_100`. A generic type is named as in [type_module]. Used by kernels.
#[doc(hidden)]
#[proc_macro]
pub fn module(input: TokenStream) -> TokenStream {
    struct Module(Ident, Tokens);
    impl Parse for Module {
        fn parse(input: ParseStream) -> Result<Self> {
            let name = match input.parse::<syn::Lit>() {
                Ok(syn::Lit::Int(i)) => format_ident!("_{}", i.base10_digits()),
                Ok(other) => return Err(Error::new(other.span(), "expected an integer")),
                Err(_) => type_module(&input.parse::<Type>()?)?,
            };
            input.parse::<Token![;]>()?;
            Ok(Module(name, input.parse()?))
        }
    }
    let Module(name, items) = parse_macro_input!(input as Module);
    quote! {
        #[allow(non_snake_case)]
        pub mod #name {
            use super::*;
            #items
        }
    }
    .into()
}

/// Implements `atomecs::ramp::Lerp` by interpolating each named field.
///
/// The type must implement `Clone`, and each field must support `f64 * field` and `field * f64` and `+`.
#[proc_macro_derive(Lerp)]
pub fn derive_lerp(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => named.named.iter().map(|f| f.ident.clone().unwrap()),
            _ => {
                return syn::Error::new_spanned(
                    name,
                    "Lerp can only be derived for structs with named fields",
                )
                .to_compile_error()
                .into()
            }
        },
        _ => {
            return syn::Error::new_spanned(name, "Lerp can only be derived for structs")
                .to_compile_error()
                .into()
        }
    };
    let (generics, types, bounds) = input.generics.split_for_impl();
    quote! {
        impl #generics ::atomecs::ramp::Lerp<#name #types> for #name #types #bounds {
            fn lerp(&self, other: &Self, amount: f64) -> Self {
                let mut output = self.clone();
                #(output.#fields = self.#fields * (1.0 - amount) + amount * other.#fields;)*
                output
            }
        }
    }
    .into()
}

/// Implements `atomecs::clear::Clearable` with the type's `Default`.
#[proc_macro_derive(Clearable)]
pub fn derive_clearable(input: TokenStream) -> TokenStream {
    let mut input = parse_macro_input!(input as DeriveInput);
    input
        .generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(Self: ::core::default::Default));
    let name = &input.ident;
    let (generics, types, bounds) = input.generics.split_for_impl();
    quote! {
        impl #generics ::atomecs::clear::Clearable for #name #types #bounds {
            fn cleared() -> Self {
                ::core::default::Default::default()
            }
        }
    }
    .into()
}
