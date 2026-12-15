//! The `#[per_atom]` and `#[gpu_component]` macros of AtomECS. Use them through `atomecs`, which explains how.
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{format_ident, quote};
use syn::{
    parse::Parser, parse_macro_input, parse_quote, spanned::Spanned, Error, Expr, Fields, FnArg,
    GenericArgument, GenericParam, Ident, ItemFn, ItemStruct, LitInt, Member, Pat, PathArguments,
    Result, Type,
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
#[proc_macro_attribute]
pub fn gpu_component(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemStruct);
    if !args.is_empty() {
        let args: Tokens = args.into();
        return Error::new(args.span(), "expected no arguments")
            .to_compile_error()
            .into();
    }
    component(item)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

fn is(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == name))
}

fn component(mut item: ItemStruct) -> Result<Tokens> {
    let kernel = quote!(::atomecs::per_atom::__kernel);
    let host = quote!(::atomecs::gpu_data);
    let name = item.ident.clone();
    let (mut put, mut get, mut size) = (vec![], vec![], vec![]);
    // The struct in kernels: only documentation is kept of its attributes.
    let mut gpu = item.clone();
    gpu.attrs.retain(|a| a.path().is_ident("doc"));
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
    Ok(quote! {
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
}

struct Arg {
    role: Role,
    name: Ident,
    /// The type behind the reference, `Res` or `Option`.
    ty: Type,
    write: bool,
    optional: bool,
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
            "expected `&Component`, `&mut Component`, `Res<Resource>` or `&mut Random`",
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
    syn::meta::parser(|meta| {
        if meta.path.is_ident("filter") {
            filter = meta.value()?.parse()?;
        } else if meta.path.is_ident("other_filter") {
            filters_others = Some(meta.path.span());
            other_filter = meta.value()?.parse()?;
        } else {
            return Err(meta.error("expected `filter = ...` or `other_filter = ...`"));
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
    let resources = with(Role::Resource).map(|a| {
        let (name, ty) = (&a.name, &a.ty);
        quote!(#name: #lib::Res<#ty>,)
    });

    // ---- Body ----
    let call = args.iter().map(|a| {
        let name = &a.name;
        match (a.role, a.write) {
            (Role::Atom, true) => quote!(&mut *#name),
            (Role::Atom | Role::Other, _) => quote!(#name),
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
    // Mark each component as changed once, rather than for every laser.
    let writes = args
        .iter()
        .filter(|a| a.write && matches!(a.role, Role::Atom | Role::Linked))
        .map(|a| &a.name);

    let kernel = kernel(&name, &item, &args, &generics)?;

    Ok(quote! {
        #(#attrs)*
        #[cfg(not(target_arch = "spirv"))]
        #[allow(clippy::too_many_arguments, clippy::type_complexity)]
        #vis fn #name<#n #params>(
            mut #atoms: #lib::Query<(#(#items,)*), (#lib::With<#lib::Atom>, #filter)>,
            #others_param
            #(#resources)*
            #source_param
            #batches: #lib::Res<#lib::AtomECSBatchStrategy>,
        )
        where
            // `Added` and `Changed` are not allowed.
            #filter: #lib::ArchetypeFilter,
            #other_filter: #lib::ArchetypeFilter,
            #(#predicates,)*
        {
            #[inline]
            #[allow(clippy::too_many_arguments)]
            #item

            #gather
            #stream_of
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
/// `name_kernel!(Types...)` makes a module `name` with the kernel in it, for the given type parameters. Each argument is
/// its own buffer, holding one value. The GPU backend joins kernels into one, and points each argument at the right
/// value for the atom; see `atomecs::gpu`.
fn kernel(name: &Ident, item: &ItemFn, args: &[Arg], generics: &syn::Generics) -> Result<Tokens> {
    let lib = quote!(::atomecs::per_atom::__kernel);
    let mut item = item.clone();
    item.vis = parse_quote!(pub);
    let physics = &item.sig.ident;

    let dollar = proc_macro2::Punct::new('$', proc_macro2::Spacing::Alone);
    let mut params = vec![];
    let mut defines = vec![];
    let mut generic_args = vec![];
    for p in &generics.params {
        match p {
            GenericParam::Type(t) => {
                let t = &t.ident;
                params.push(quote!(#dollar #t:ty));
                defines.push(quote!(type #t = #dollar #t;));
                generic_args.push(t);
            }
            GenericParam::Const(c) => {
                let (n, ty) = (&c.ident, &c.ty);
                params.push(quote!(#dollar #n:expr));
                defines.push(quote!(const #n: #ty = #dollar #n;));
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
                    use #lib::spirv_std::{self, spirv};
                    #(#defines)*
                    #[spirv(compute(threads(1)))]
                    pub fn kernel(#(#inputs),*) {
                        #(#load)*
                        #physics::<#(#generic_args),*>(#(#pass),*);
                        #(#store)*
                    }
                }
            };
        }
    })
}
